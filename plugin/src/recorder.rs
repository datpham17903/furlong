//! Notices races in the game, hands them to the overlay and saves them.
//!
//! The game keeps the race it is about to show in one object. Right after that
//! object has been filled, it is read. Another thread writes it to a file. Team
//! Trials arrive as a single answer from the server, which is saved instead of
//! their races.
//!
//! Where the game's methods cannot be watched, for example on phones, the object is
//! looked at twice per second instead. This finds every race, but some of the
//! training data may be missing, and Team Trials are saved race by race.
//!
//! Which methods to watch was learned from horseACT by ayaliz. No code was taken
//! from it, and it is not needed.

use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use furlong_core::record::{self, Moment};
use furlong_ui::Recorder;
use serde_json::Value;

use crate::api::{self, Api};
use crate::{clock, platform};
use crate::il2cpp::{Functions, Method, Plan, Ptr, Reader};

const FACTORS: Plan = Plan::Fields(&[("factorDataArray", Plan::Values)]);

const TRAINED: Plan = Plan::Fields(&[
    ("supportCardArray", Plan::Values),
    ("successionCharaList", FACTORS),
    ("factorDataArray", Plan::Values),
    ("acquiredSkillArray", Plan::Values),
]);

const RACE: Plan = Plan::Fields(&[
    ("raceCourseSet", Plan::Values),
    ("playerTeamMemberArray", Plan::Values),
    (
        "raceHorse",
        Plan::Fields(&[
            // Straight from the server: skills, aptitudes, stats.
            ("responseHorseData", Plan::Everything(3)),
            ("trainedCharaData", TRAINED),
        ]),
    ),
]);

/// How long to wait for the training data of a race before saving it without.
const PATIENCE: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub folder: PathBuf,
    pub record: bool,
    pub career: bool,
}

static CONFIG: Mutex<Option<Config>> = Mutex::new(None);
/// The race that comes next, until the overlay takes it.
static NEXT: Mutex<Option<Arc<Value>>> = Mutex::new(None);
static STATUS: Mutex<Recorder> = Mutex::new(Recorder::Starting);
static LOOKS: AtomicBool = AtomicBool::new(false);
static GAME: OnceLock<Game> = OnceLock::new();
static MEMORY: Mutex<Memory> = Mutex::new(Memory { reader: None, trained: None, incomplete: 0 });

/// What does not change after the start.
struct Game {
    functions: Functions,
    race_manager: Ptr,
    race_info: Method,
    races: Mutex<Sender<Recorded>>,
}
// The pointers in it stay valid as long as the game runs.
unsafe impl Send for Game {}
unsafe impl Sync for Game {}

struct Memory {
    reader: Option<Reader>,
    /// Training data that the game received apart from a race, by the owner and
    /// the number of the uma.
    trained: Option<HashMap<(i64, i64), Value>>,
    /// Address of the race that lacks training data.
    incomplete: usize,
}
// The pointers in it belong to classes, which are never unloaded.
unsafe impl Send for Memory {}

struct Recorded {
    race: Arc<Value>,
    complete: bool,
    moment: Moment,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn configure(config: Config) {
    *lock(&CONFIG) = Some(config);
}

pub fn status() -> Recorder {
    lock(&STATUS).clone()
}

/// Called once the game is ready. Does nothing after the first time.
pub fn start() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, SeqCst) {
        return;
    }
    // Looking for the methods takes a moment, so it gets its own thread.
    let thread = std::thread::Builder::new().name("furlong-recorder".into()).spawn(|| {
        let attempt = || catch_unwind(install).unwrap_or_else(|_| Err("internal error".into()));
        let mut result = attempt();
        // Without a signal that the game is ready, this may be too early.
        let mut left = if platform::HOOKS { 0 } else { 60 };
        while result.is_err() && left > 0 {
            std::thread::sleep(Duration::from_secs(2));
            result = attempt();
            left -= 1;
        }
        *lock(&STATUS) = match result {
            Ok(()) => Recorder::Ready,
            Err(reason) => {
                log(&format!("Races cannot be recorded: {reason}"));
                Recorder::Failed(format!("Not possible with this version of the game: {reason}"))
            }
        };
    });
    if thread.is_err() {
        *lock(&STATUS) = Recorder::Failed("No thread could be started".into());
    }
}

fn log(message: &str) {
    if let Some(api) = api::get() {
        api.info(message);
    }
}

fn install() -> Result<(), String> {
    let api = api::get().ok_or("Hachimi Edge is not ready")?;
    let functions = unsafe { Functions::load(|name| api.unity_function(name)) }?;
    unsafe { functions.attached(|| watch(api, functions)) }
}

/// Finds the methods of interest and hooks them.
unsafe fn watch(api: &Api, functions: Functions) -> Result<(), String> {
    let image = api.assembly(c"umamusume.dll").ok_or("the game's code was not found")?;
    let class = |name: &std::ffi::CStr| {
        let class = functions.class(image, c"Gallop", name);
        class.ok_or_else(|| format!("{} was not found", name.to_string_lossy()))
    };
    let race_manager = class(c"RaceManager")?;
    let race_info = functions
        .method(race_manager, c"get_RaceInfo", 0)
        .ok_or("RaceManager.get_RaceInfo was not found")?;
    let (races, received) = channel();
    std::thread::Builder::new()
        .name("furlong-save".into())
        .spawn(move || save_loop(received))
        .map_err(|e| e.to_string())?;
    let _ = GAME.set(Game { functions, race_manager, race_info, races: Mutex::new(races) });

    let create = || {
        let create = functions.method(class(c"RaceInitializer")?, c"CreateRaceInfo", 1);
        race_created::install(api, create.ok_or("CreateRaceInfo was not found")?)
    };
    let watched = if platform::HOOKS { create() } else { Err("not on this device".into()) };
    if let Err(reason) = watched {
        let reason = platform::rival().map_or(reason, str::to_owned);
        log(&format!("Ready to record races by looking for them ({reason})"));
        LOOKS.store(true, SeqCst);
        return Ok(());
    }
    // Everything below is extra: races are recorded without it, too.
    let extra = |name: &str, method: Option<Method>, install: Install| {
        let problem = match method {
            Some(method) => install(api, method).err(),
            None => Some("not found".to_owned()),
        };
        if let Some(problem) = problem {
            log(&format!("{name}: {problem}"));
        }
    };
    let trained = "TrainedChara[]";
    let method = class(c"RaceUtil")
        .ok()
        .and_then(|class| functions.method_with(class, "SetTrainedCharaData", trained));
    extra("Training data", method, training_received::install);
    let method = class(c"ChampionsLobbyViewController")
        .ok()
        .and_then(|class| functions.method_with(class, "StartRace", trained));
    extra("Training data of Champions Meetings", method, champions_started::install);
    let method = functions
        .classes(image, "TeamStadiumResult")
        .into_iter()
        .find_map(|class| functions.method_with(class, ".ctor", "CommonResponse"));
    extra("Team Trials", method, team_trials_received::install);
    log("Ready to record races");
    Ok(())
}

type Install = fn(&Api, Method) -> Result<(), String>;

/// More than any of the watched methods uses. Methods take integers and
/// pointers only, so passing on whatever is in these places is always right.
const ARGUMENTS: usize = 10;

/// Defines a hook that runs the original method in between two functions.
///
/// The game may throw an exception through the hook, so nothing that needs to be
/// cleaned up may be alive while the original runs.
macro_rules! hook {
    ($name:ident, before: $before:expr, after: $after:expr) => {
        mod $name {
            use super::*;

            static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
            static ARGUMENT: AtomicUsize = AtomicUsize::new(0);

            pub fn install(api: &Api, method: Method) -> Result<(), String> {
                ARGUMENT.store(method.argument, SeqCst);
                let original = unsafe { api.hook(method.address, detour as *const () as usize) };
                ORIGINAL.store(original.ok_or("the method could not be hooked")?, SeqCst);
                Ok(())
            }

            #[allow(clippy::too_many_arguments)]
            unsafe extern "C-unwind" fn detour(
                a: usize, b: usize, c: usize, d: usize, e: usize,
                f: usize, g: usize, h: usize, i: usize, j: usize,
            ) -> usize {
                type Original = unsafe extern "C-unwind" fn(
                    usize, usize, usize, usize, usize,
                    usize, usize, usize, usize, usize,
                ) -> usize;
                let argument = [a, b, c, d, e, f, g, h, i, j][ARGUMENT.load(SeqCst) % ARGUMENTS];
                guarded($before, argument);
                // The hook is active a moment before `install` knows the original.
                while ORIGINAL.load(SeqCst) == 0 {
                    std::thread::yield_now();
                }
                let original: Original = std::mem::transmute(ORIGINAL.load(SeqCst));
                let result = original(a, b, c, d, e, f, g, h, i, j);
                guarded($after, argument);
                result
            }
        }
    };
}

hook!(race_created, before: nothing, after: on_race_created);
hook!(training_received, before: on_training_received, after: complete_race);
hook!(champions_started, before: on_training_received, after: complete_race);
hook!(team_trials_received, before: nothing, after: on_team_trials);

unsafe fn nothing(_argument: Ptr) {}

thread_local! {
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

/// Nothing that goes wrong in here may reach the game.
fn guarded(work: unsafe fn(Ptr), argument: usize) {
    // The game's code that is called while reading a race may run into a hook.
    if BUSY.replace(true) {
        return;
    }
    let work = AssertUnwindSafe(|| unsafe { work(argument as *mut c_void) });
    if catch_unwind(work).is_err() {
        log("A race could not be read (internal error)");
    }
    BUSY.set(false);
}

/// Whether new races have to be looked for with [`look`].
pub fn looks() -> bool {
    LOOKS.load(SeqCst)
}

/// Checks for a new race. Only for the game's thread.
pub fn look() {
    if GAME.get().is_some_and(|game| unsafe { game.functions.knows_thread() }) {
        guarded(|_| unsafe { look_for_race() }, 0);
    }
}

/// The race that [`look`] has found.
struct Seen {
    /// Addresses of the race and its replay.
    race: (usize, usize),
    since: Instant,
    /// How often it was read.
    reads: usize,
}

static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

/// When to look again for training data, after a race was found.
const AGAIN: [Duration; 3] =
    [Duration::from_secs(4), Duration::from_secs(12), Duration::from_secs(40)];

unsafe fn look_for_race() {
    let Some(game) = GAME.get() else { return };
    let race = current_race(game);
    let replay = with_memory(game, |reader, _| reader.object_field(race, "simDataBase64"));
    let mut seen = lock(&SEEN);
    if race.is_null() || replay.is_null() {
        *seen = None;
        return;
    }
    let found = (race as usize, replay as usize);
    let Some(known) = seen.as_mut().filter(|seen| seen.race == found) else {
        // Read it the next time, when the game is certain to have finished it.
        *seen = Some(Seen { race: found, since: Instant::now(), reads: 0 });
        return;
    };
    if known.reads == 0 {
        known.reads = 1;
        read_race(game, race, null_mut(), true);
    } else if AGAIN.get(known.reads - 1).is_some_and(|wait| known.since.elapsed() > *wait) {
        known.reads += 1;
        if with_memory(game, |_, rest| *rest.incomplete == race as usize) {
            read_race(game, race, null_mut(), false);
        }
    }
}

fn recording() -> bool {
    lock(&CONFIG).as_ref().is_none_or(|config| config.record)
}

/// The race that the game is about to show. Every race is only returned once.
pub fn take_next() -> Option<Arc<Value>> {
    lock(&NEXT).take()
}

/// Reads something from the game, if this is one of its threads. `work` also gets
/// the class of the race manager.
pub fn on_game_thread<T>(work: impl FnOnce(&Functions, &mut Reader, Ptr) -> T) -> Option<T> {
    let game = GAME.get().filter(|game| unsafe { game.functions.knows_thread() })?;
    if BUSY.replace(true) {
        return None;
    }
    let work = AssertUnwindSafe(|| {
        with_memory(game, |reader, _| work(&game.functions, reader, game.race_manager))
    });
    let result = catch_unwind(work).ok();
    BUSY.set(false);
    result
}

/// Makes this thread known to Unity for good. Returns whether that was possible.
#[cfg(target_os = "android")]
pub fn attach_thread() -> bool {
    let Some(game) = GAME.get() else { return false };
    unsafe { game.functions.attach_for_good() }
}

/// Runs `work` with the reader, which is created on first use.
fn with_memory<T>(game: &Game, work: impl FnOnce(&mut Reader, &mut Rest) -> T) -> T {
    let mut memory = lock(&MEMORY);
    let Memory { reader, trained, incomplete } = &mut *memory;
    let reader = reader.get_or_insert_with(|| Reader::new(game.functions));
    work(reader, &mut Rest { trained: trained.get_or_insert_default(), incomplete })
}

struct Rest<'a> {
    trained: &'a mut HashMap<(i64, i64), Value>,
    incomplete: &'a mut usize,
}

/// Null without a race.
unsafe fn current_race(game: &Game) -> Ptr {
    game.functions.call(game.race_info, null_mut(), &mut []).unwrap_or(null_mut())
}

/// The argument describes the race that has just been set up.
unsafe fn on_race_created(argument: Ptr) {
    let Some(game) = GAME.get() else { return };
    let race = current_race(game);
    if race.is_null() {
        return;
    }
    let source = with_memory(game, |reader, rest| {
        *rest.incomplete = 0;
        reader.object_field(argument, "trainedCharaDataAccessor")
    });
    read_race(game, race, source, true);
}

/// Training data came in after the race. Reads the race again if it lacked some.
unsafe fn complete_race(_argument: Ptr) {
    let Some(game) = GAME.get().filter(|_| recording()) else { return };
    let waiting = with_memory(game, |_, rest| std::mem::take(rest.incomplete));
    if waiting == 0 {
        return;
    }
    let race = current_race(game);
    if race as usize == waiting {
        read_race(game, race, null_mut(), false);
    }
}

unsafe fn read_race(game: &Game, race: Ptr, source: Ptr, is_new: bool) {
    let recorded = with_memory(game, |reader, rest| {
        let mut value = reader.read(race, &RACE);
        // Without a replay there is nothing to show.
        record::fingerprint(&value)?;
        let complete = add_training_data(game, reader, rest.trained, race, source, &mut value);
        *rest.incomplete = if complete { 0 } else { race as usize };
        Some(Recorded { race: Arc::new(value), complete, moment: platform::now() })
    });
    let Some(recorded) = recorded else { return };
    // Also while the overlay is off: it can be turned on at any time.
    if is_new {
        *lock(&NEXT) = Some(recorded.race.clone());
        clock::watch();
    }
    // Team Trials are saved together, from the answer of the server, if possible.
    if recording() && (looks() || recorded.race["raceType"] != "TeamStadium") {
        let _ = lock(&game.races).send(recorded);
    }
}

/// Looks up the training data that the race does not have itself. Returns
/// whether every player's uma has some.
unsafe fn add_training_data(
    game: &Game,
    reader: &mut Reader,
    received: &HashMap<(i64, i64), Value>,
    race: Ptr,
    source: Ptr,
    value: &mut Value,
) -> bool {
    let runners = reader.object_field(race, "raceHorse");
    let mut complete = true;
    for (i, runner) in reader.elements(runners).into_iter().enumerate() {
        if runner.is_null() || !value["raceHorse"][i]["trainedCharaData"].is_null() {
            continue;
        }
        let response = reader.object_field(runner, "responseHorseData");
        let id = reader.integer_field(response, "trained_chara_id").unwrap_or(0);
        let mut owner = reader.integer_field(response, "viewer_id").unwrap_or(0);
        // Umas without an owner are run by the game.
        if id == 0 || owner == 0 {
            continue;
        }
        let mut number = id as i32;
        let (owner_at, number_at) = ((&raw mut owner).cast(), (&raw mut number).cast());
        let mut found = None;
        if !source.is_null() {
            let name = c"GetTrainedCharaData";
            found = game
                .functions
                .invoke(source, name, &mut [owner_at, number_at])
                .or_else(|| game.functions.invoke(source, name, &mut [number_at]))
                .map(|trained| reader.read(trained, &TRAINED));
        }
        match found.or_else(|| received.get(&(owner, id)).cloned()) {
            Some(trained) => {
                if let Some(runner) = value["raceHorse"][i].as_object_mut() {
                    runner.insert("trainedCharaData".into(), trained);
                }
            }
            None => complete = false,
        }
    }
    complete
}

/// Keeps training data that the game received, until a race needs it.
unsafe fn on_training_received(argument: Ptr) {
    let Some(game) = GAME.get().filter(|_| recording()) else { return };
    with_memory(game, |reader, rest| {
        // Only the umas of the last few rooms are of interest.
        if rest.trained.len() > 200 {
            rest.trained.clear();
        }
        for trained in reader.elements(argument) {
            if trained.is_null() {
                continue;
            }
            let owner = reader.integer_field(trained, "viewer_id");
            let id = reader.integer_field(trained, "trained_chara_id");
            if let (Some(owner), Some(id)) = (owner, id) {
                let value = reader.read(trained, &Plan::Everything(4));
                rest.trained.insert((owner, id), value);
            }
        }
    });
}

unsafe fn on_team_trials(argument: Ptr) {
    let Some(game) = GAME.get().filter(|_| recording()) else { return };
    let race = with_memory(game, |reader, _| reader.read(argument, &Plan::Everything(6)));
    if record::is_team_trial(&race) && record::fingerprint(&race).is_some() {
        let recorded = Recorded { race: Arc::new(race), complete: true, moment: platform::now() };
        let _ = lock(&game.races).send(recorded);
    }
}

/// Writes the files, away from the game's own threads.
fn save_loop(races: Receiver<Recorded>) {
    let mut next = None;
    let mut last = Arc::new(Value::Null);
    while let Some(mut recorded) = next.take().or_else(|| races.recv().ok()) {
        while !recorded.complete {
            // The same race usually follows with its training data.
            match races.recv_timeout(PATIENCE) {
                Ok(more) if same_race(&more, &recorded) => recorded = more,
                Ok(other) => {
                    next = Some(other);
                    break;
                }
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
            }
        }
        // The game may set up the same race twice in a row.
        if recorded.race == last {
            continue;
        }
        last = recorded.race.clone();
        if catch_unwind(AssertUnwindSafe(|| save(recorded))).is_err() {
            log("A race could not be saved (internal error)");
        }
    }
}

fn same_race(a: &Recorded, b: &Recorded) -> bool {
    record::fingerprint(&a.race) == record::fingerprint(&b.race)
}

fn save(recorded: Recorded) {
    let Some(config) = lock(&CONFIG).clone() else { return };
    if recorded.race["raceType"] == "Single" && !config.career {
        return;
    }
    let mut race = Arc::unwrap_or_clone(recorded.race);
    race["writer"] = concat!("furlong ", env!("CARGO_PKG_VERSION")).into();
    match record::save(&config.folder, &race, recorded.moment) {
        // The interface finds the new file by itself.
        Ok(path) => log(&format!("Race saved to {}", path.display())),
        Err(error) => {
            if let Some(api) = api::get() {
                api.error(&format!("The race could not be saved: {error}"));
                api.notify("Furlong could not save the race. The log has the details.");
            }
        }
    }
}
