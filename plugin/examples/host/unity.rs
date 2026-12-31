//! A stand-in for the part of Unity's IL2CPP that the plugin uses.
//!
//! Objects are built from race files and laid out in memory the way Unity does
//! it. The game's methods exist as functions that can be hooked.

use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, Ordering::SeqCst};
use std::sync::Mutex;

use serde_json::{json, Value};

pub type Ptr = *mut c_void;

const STATIC: u32 = 0x10;
const LITERAL: u32 = 0x40;
/// Protected numbers are stored scrambled with this.
const KEY: i64 = 0x5a17_4b2c;

struct Type {
    kind: i32,
    class: *mut Class,
}

struct Field {
    name: CString,
    flags: u32,
    offset: usize,
    kind: Type,
    /// Of the constants in an enumeration.
    value: i32,
}

#[repr(C)]
struct Method {
    /// Has to come first. The plugin reads it from there.
    #[allow(dead_code)]
    address: usize,
    name: CString,
    flags: u32,
    parameters: Vec<Type>,
    invoke: Option<unsafe fn(Ptr, *mut Ptr) -> Ptr>,
}

struct Class {
    name: CString,
    parent: *mut Class,
    element: *mut Class,
    fields: Vec<*mut Field>,
    methods: Vec<*mut Method>,
    is_value: bool,
    is_enum: bool,
    /// Has its static fields.
    is_ready: bool,
    size: usize,
}

static CLASSES: Mutex<Vec<usize>> = Mutex::new(Vec::new());
static HOOKS: Mutex<Option<HashMap<usize, usize>>> = Mutex::new(None);
/// Threads that are attached at the moment.
pub static ATTACHED: AtomicI32 = AtomicI32::new(0);
static RACE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
/// The race manager, while there is one.
static MANAGER: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
static STATE: AtomicI32 = AtomicI32::new(0);
/// How often the plugin has asked for the state of the race.
pub static ASKED: AtomicI32 = AtomicI32::new(0);

thread_local! {
    static KNOWN: Cell<bool> = const { Cell::new(false) };
    /// What the accessor of the current race returns, by number.
    static TRAINED: Cell<*const HashMap<i32, Ptr>> = const { Cell::new(std::ptr::null()) };
}

/// Marks this thread as the one the game runs on.
pub fn on_game_thread() {
    KNOWN.set(true);
}

fn check() {
    // Unity crashes when a thread that it does not know touches objects.
    if !KNOWN.get() {
        eprintln!("FAILED a thread uses Unity without being attached");
        std::process::abort();
    }
}

/// Reserves zeroed memory for good.
unsafe fn memory(size: usize) -> Ptr {
    Box::leak(vec![0u64; size.div_ceil(8)].into_boxed_slice()).as_mut_ptr().cast()
}

fn new_class(name: &str) -> *mut Class {
    let class = Box::into_raw(Box::new(Class {
        name: CString::new(name).unwrap(),
        parent: null_mut(),
        element: null_mut(),
        fields: Vec::new(),
        methods: Vec::new(),
        is_value: false,
        is_enum: false,
        is_ready: false,
        size: 16,
    }));
    CLASSES.lock().unwrap().push(class as usize);
    class
}

fn class(name: &str) -> *mut Class {
    let find = || {
        let classes = CLASSES.lock().unwrap();
        let mut classes = classes.iter().map(|c| *c as *mut Class);
        classes.find(|c| unsafe { &**c }.name.to_str() == Ok(name))
    };
    find().unwrap_or_else(|| new_class(name))
}

unsafe fn array_class(element: *mut Class) -> *mut Class {
    let array = class(&format!("{}[]", (*element).name.to_str().unwrap()));
    (*array).element = element;
    array
}

unsafe fn add_field(class: *mut Class, name: &str, flags: u32, kind: Type, size: usize) -> usize {
    let offset = (*class).size.next_multiple_of(size.clamp(1, 8));
    let field = Field { name: CString::new(name).unwrap(), flags, offset, kind, value: 0 };
    (*class).fields.push(Box::into_raw(Box::new(field)));
    if flags & STATIC == 0 {
        (*class).size = offset + size;
    }
    offset
}

const INT: Type = Type { kind: 0x08, class: null_mut() };
const LONG: Type = Type { kind: 0x0a, class: null_mut() };

/// `ObscuredInt` and `ObscuredLong`, which are structures in Unity.
unsafe fn obscured(long: bool) -> *mut Class {
    let found = class(if long { "ObscuredLong" } else { "ObscuredInt" });
    if (*found).fields.is_empty() {
        let (kind, size) = if long { (LONG, 8) } else { (INT, 4) };
        add_field(found, "currentCryptoKey", 0, Type { ..kind }, size);
        add_field(found, "hiddenValue", 0, kind, size);
        add_field(found, "inited", 0, Type { kind: 2, class: null_mut() }, 1);
        (*found).is_value = true;
    }
    found
}

unsafe fn enumeration(name: &str, constants: &[(&str, i32)]) -> *mut Class {
    let found = class(name);
    if (*found).fields.is_empty() {
        add_field(found, "value__", 0, INT, 4);
        for (name, value) in constants {
            let own = Type { kind: 0x11, class: found };
            add_field(found, name, STATIC | LITERAL, own, 4);
            (**(*found).fields.last().unwrap()).value = *value;
        }
        (*found).is_value = true;
        (*found).is_enum = true;
    }
    found
}

fn constants(field: &str) -> Option<(&'static str, &'static [(&'static str, i32)])> {
    Some(match field {
        "<RaceType>k__BackingField" => (
            "RaceType",
            &[("None", 0), ("Single", 1), ("TeamStadium", 5), ("RoomMatch", 8), ("Champions", 9), ("Practice", 10)],
        ),
        "<GroundCondition>k__BackingField" => {
            ("GroundCondition", &[("Good", 1), ("Soft", 2), ("Hard", 3), ("Bad", 4)])
        }
        "<Weather>k__BackingField" => {
            ("Weather", &[("Sunny", 1), ("Cloudy", 2), ("Rainy", 3), ("Snow", 4)])
        }
        "<Season>k__BackingField" => {
            ("Season", &[("Spring", 1), ("Summer", 2), ("Fall", 3), ("Winter", 4), ("CherryBlossom", 5)])
        }
        _ => return None,
    })
}

/// How a value of a race file is stored: its type and size.
unsafe fn layout(name: &str, value: &Value, samples: &[&Value]) -> (Type, usize) {
    let plain = |kind, size| (Type { kind, class: null_mut() }, size);
    match value {
        Value::Bool(_) => plain(0x02, 1),
        Value::Number(_) => match name {
            // Every way in which the game stores numbers.
            "viewer_id" => plain(0x0a, 8),
            "speed" | "FactorId" | "<SupportCardId>k__BackingField" => {
                (Type { kind: 0x11, class: obscured(false) }, 12)
            }
            "fan_count" => (Type { kind: 0x11, class: obscured(true) }, 24),
            "gate_no" => plain(0x05, 1),
            "popularity" => plain(0x06, 2),
            "rarity" => plain(0x07, 2),
            "motivation" => plain(0x04, 1),
            _ => plain(0x08, 4),
        },
        Value::String(_) => match constants(name) {
            Some((class, names)) => {
                (Type { kind: 0x11, class: enumeration(class, names) }, 4)
            }
            None => (Type { kind: 0x0e, class: class("String") }, 8),
        },
        Value::Array(_) => {
            let all: Vec<&Value> =
                samples.iter().filter_map(|s| s.as_array()).flatten().collect();
            let element = class_for(&type_name(name), &all);
            (Type { kind: 0x1d, class: array_class(element) }, 8)
        }
        Value::Object(_) => (Type { kind: 0x12, class: class_for(&type_name(name), samples) }, 8),
        Value::Null => plain(0x1c, 8),
    }
}

fn type_name(field: &str) -> String {
    match field {
        "<TrainedCharaData>k__BackingField" => "TrainedCharaData".into(),
        "<SuccessionCharaList>k__BackingField" => "List`1".into(),
        "trained_chara_array" => "TrainedChara".into(),
        _ => format!("{}Type", field.trim_matches(['<', '_']).split('>').next().unwrap()),
    }
}

/// A class with the fields of all samples.
unsafe fn class_for(name: &str, samples: &[&Value]) -> *mut Class {
    let found = class(name);
    if !(*found).fields.is_empty() {
        return found;
    }
    let mut parts: Vec<(&str, Vec<&Value>)> = Vec::new();
    for (key, value) in samples.iter().filter_map(|s| s.as_object()).flatten() {
        match parts.iter_mut().find(|(k, _)| k == key) {
            Some((_, values)) => values.push(value),
            None => parts.push((key, vec![value])),
        }
    }
    // Fields that must not be followed, or not be saved.
    let float = || Type { kind: 0x0c, class: null_mut() };
    add_field(found, "Instance", STATIC, Type { kind: 0x12, class: found }, 8);
    // Data from the server never links to anything else.
    if parts.iter().any(|(key, _)| key.starts_with('<')) {
        add_field(found, "_owner", 0, Type { kind: 0x12, class: found }, 8);
    }
    add_field(found, "_distance", 0, float(), 4);
    if name == "responseHorseDataType" {
        let pair = class("Pair");
        add_field(pair, "first", 0, Type { kind: 0x0d, class: null_mut() }, 8);
        add_field(pair, "second", 0, Type { kind: 0x11, class: obscured(false) }, 12);
        (*pair).is_value = true;
        add_field(found, "pair", 0, Type { kind: 0x11, class: pair }, 24);
    }
    for (key, values) in &parts {
        let first = values.iter().find(|v| !v.is_null()).copied().unwrap_or(&Value::Null);
        let (kind, size) = layout(key, first, values);
        add_field(found, key, 0, kind, size);
    }
    if name == "List`1" {
        add_field(found, "_size", 0, INT, 4);
    }
    // Half of the fields are inherited in some classes.
    if name == "TrainedCharaData" {
        let base = new_class("TrainedCharaDataBase");
        (*base).fields = (*found).fields.split_off(4);
        (*base).size = (*found).size;
        (*found).parent = base;
    }
    found
}

unsafe fn string(value: &str) -> Ptr {
    let units: Vec<u16> = value.encode_utf16().collect();
    let object = memory(22 + units.len() * 2);
    object.cast::<Ptr>().write(class("String").cast());
    object.byte_add(16).cast::<i32>().write(units.len() as i32);
    object.byte_add(20).cast::<u16>().copy_from(units.as_ptr(), units.len());
    object
}

/// `spare` places at the end stay empty.
unsafe fn array(class: *mut Class, values: &[Value], spare: usize) -> Ptr {
    let length = values.len() + spare;
    let object = memory(32 + length * 8);
    object.cast::<Ptr>().write(class.cast());
    object.byte_add(24).cast::<usize>().write(length);
    for (i, value) in values.iter().enumerate() {
        if !value.is_null() {
            object.byte_add(32 + i * 8).cast::<Ptr>().write(object_of((*class).element, value));
        }
    }
    object
}

unsafe fn object_of(class: *mut Class, value: &Value) -> Ptr {
    let object = memory((*class).size);
    object.cast::<Ptr>().write(class.cast());
    let mut current = class;
    while !current.is_null() {
        for field in &(*current).fields {
            let field = &**field;
            let at = object.byte_add(field.offset);
            let name = field.name.to_str().unwrap();
            match name {
                _ if field.flags & STATIC != 0 => {}
                "_owner" => at.cast::<Ptr>().write(object),
                "_distance" => at.cast::<f32>().write(2.5),
                "_size" => at.cast::<i32>().write(value["_items"].as_array().unwrap().len() as i32),
                "pair" => {
                    at.cast::<f64>().write(0.25);
                    write_obscured(at.byte_add(8), 77, false);
                }
                _ => write(at, name, &field.kind, &value[name]),
            }
        }
        current = (*current).parent;
    }
    object
}

unsafe fn write_obscured(at: Ptr, value: i64, long: bool) {
    if long {
        at.cast::<[i64; 2]>().write_unaligned([KEY, value ^ KEY]);
    } else {
        at.cast::<[i32; 2]>().write_unaligned([KEY as i32, value as i32 ^ KEY as i32]);
    }
}

unsafe fn write(at: Ptr, name: &str, kind: &Type, value: &Value) {
    let number = || value.as_i64().unwrap_or(0);
    match kind.kind {
        0x02 => at.cast::<bool>().write(value.as_bool().unwrap_or(false)),
        0x04 | 0x05 => at.cast::<u8>().write(number() as u8),
        0x06 | 0x07 => at.cast::<u16>().write(number() as u16),
        0x08 => at.cast::<i32>().write(number() as i32),
        0x0a => at.cast::<i64>().write(number()),
        0x11 if (*kind.class).is_enum => {
            let constant = constants(name).unwrap().1.iter().find(|c| Some(c.0) == value.as_str());
            at.cast::<i32>().write(constant.map_or(0, |c| c.1));
        }
        0x11 => write_obscured(at, number(), (*kind.class).name.to_str() == Ok("ObscuredLong")),
        _ => at.cast::<Ptr>().write(match value {
            Value::Null => null_mut(),
            Value::String(text) => string(text),
            Value::Array(values) if name == "_items" => array(kind.class, values, 3),
            Value::Array(values) => array(kind.class, values, 0),
            _ => object_of(kind.class, value),
        }),
    }
}

/// Creates an object from a part of a race file.
unsafe fn create(name: &str, value: &Value) -> Ptr {
    object_of(class_for(name, &[value]), value)
}

// ---- What Unity exports ----

unsafe extern "C" fn domain_get() -> Ptr {
    1 as Ptr
}
unsafe extern "C" fn thread_attach(_domain: Ptr) -> Ptr {
    ATTACHED.fetch_add(1, SeqCst);
    KNOWN.set(true);
    2 as Ptr
}
unsafe extern "C" fn thread_detach(_thread: Ptr) {
    ATTACHED.fetch_sub(1, SeqCst);
    KNOWN.set(false);
}
unsafe extern "C" fn image_get_class_count(_image: Ptr) -> usize {
    CLASSES.lock().unwrap().len()
}
unsafe extern "C" fn image_get_class(_image: Ptr, index: usize) -> Ptr {
    CLASSES.lock().unwrap()[index] as Ptr
}
unsafe extern "C" fn class_from_name(_: Ptr, space: *const c_char, name: *const c_char) -> Ptr {
    assert_eq!(CStr::from_ptr(space), c"Gallop");
    let name = CStr::from_ptr(name);
    let classes = CLASSES.lock().unwrap();
    let mut classes = classes.iter().map(|c| *c as *mut Class);
    classes.find(|c| (**c).name.as_c_str() == name).map_or(null_mut(), |c| c.cast())
}
unsafe extern "C" fn class_from_type(kind: *mut Type) -> Ptr {
    (*kind).class.cast()
}
unsafe extern "C" fn class_get_name(class: *mut Class) -> *const c_char {
    check();
    (*class).name.as_ptr()
}
unsafe extern "C" fn class_get_parent(class: *mut Class) -> Ptr {
    (*class).parent.cast()
}
unsafe fn next<T>(all: &[*mut T], position: *mut usize) -> Ptr {
    let item = all.get(*position).map_or(null_mut(), |item| item.cast());
    *position += 1;
    item
}
unsafe extern "C" fn class_get_fields(class: *mut Class, position: *mut usize) -> Ptr {
    next(&(*class).fields, position)
}
unsafe extern "C" fn class_get_methods(class: *mut Class, position: *mut usize) -> Ptr {
    next(&(*class).methods, position)
}
unsafe extern "C" fn class_get_method_from_name(
    class: *mut Class,
    name: *const c_char,
    count: i32,
) -> Ptr {
    let name = CStr::from_ptr(name);
    let fits = |m: &&*mut Method| {
        (***m).name.as_c_str() == name && (***m).parameters.len() as i32 == count
    };
    (*class).methods.iter().find(fits).map_or(null_mut(), |m| m.cast())
}
unsafe extern "C" fn class_get_element_class(class: *mut Class) -> Ptr {
    (*class).element.cast()
}
unsafe extern "C" fn class_is_enum(class: *mut Class) -> bool {
    (*class).is_enum
}
unsafe extern "C" fn class_is_valuetype(class: *mut Class) -> bool {
    (*class).is_value
}
unsafe extern "C" fn class_value_size(class: *mut Class, _align: *mut u32) -> i32 {
    (*class).size as i32 - 16
}
unsafe extern "C" fn field_get_name(field: *mut Field) -> *const c_char {
    (*field).name.as_ptr()
}
unsafe extern "C" fn field_get_flags(field: *mut Field) -> u32 {
    (*field).flags
}
unsafe extern "C" fn field_get_offset(field: *mut Field) -> usize {
    (*field).offset
}
unsafe extern "C" fn field_get_type(field: *mut Field) -> *mut Type {
    &raw mut (*field).kind
}
unsafe extern "C" fn field_static_get_value(field: *mut Field, value: *mut i32) {
    check();
    if (*field).name.as_c_str() == c"_instance" {
        assert!((*class("MonoSingleton`1")).is_ready, "static fields do not exist yet");
        value.cast::<Ptr>().write(MANAGER.load(SeqCst));
    } else {
        *value = (*field).value;
    }
}
unsafe extern "C" fn runtime_class_init(class: *mut Class) {
    (*class).is_ready = true;
}
unsafe extern "C" fn thread_current() -> Ptr {
    if KNOWN.get() { 2 as Ptr } else { null_mut() }
}
unsafe extern "C" fn type_get_type(kind: *mut Type) -> i32 {
    (*kind).kind
}
unsafe extern "C" fn method_get_name(method: *mut Method) -> *const c_char {
    (*method).name.as_ptr()
}
unsafe extern "C" fn method_get_flags(method: *mut Method, _: *mut u32) -> u32 {
    (*method).flags
}
unsafe extern "C" fn method_get_param_count(method: *mut Method) -> u32 {
    (*method).parameters.len() as u32
}
unsafe extern "C" fn method_get_param(method: *mut Method, index: u32) -> *mut Type {
    let parameters = &mut (*method).parameters;
    &raw mut parameters[index as usize]
}
unsafe extern "C" fn object_get_class(object: Ptr) -> Ptr {
    check();
    *object.cast::<Ptr>()
}
unsafe extern "C" fn array_length(array: Ptr) -> u32 {
    *array.byte_add(24).cast::<u32>()
}
unsafe extern "C" fn string_length(string: Ptr) -> i32 {
    *string.byte_add(16).cast::<i32>()
}
unsafe extern "C" fn string_chars(string: Ptr) -> *const u16 {
    string.byte_add(20).cast()
}
unsafe extern "C" fn runtime_invoke(
    method: *mut Method,
    object: Ptr,
    arguments: *mut Ptr,
    _exception: *mut Ptr,
) -> Ptr {
    (*method).invoke.expect("only callable methods are called")(object, arguments)
}

pub unsafe extern "C" fn resolve_symbol(name: *const c_char) -> Ptr {
    macro_rules! find {
        ($($function:ident)*) => {
            match CStr::from_ptr(name).to_str().unwrap().strip_prefix("il2cpp_").unwrap() {
                $(stringify!($function) => $function as *const () as Ptr,)*
                _ => null_mut(),
            }
        };
    }
    find!(
        domain_get thread_attach thread_detach image_get_class_count image_get_class
        class_from_name class_from_type class_get_name class_get_parent class_get_fields
        class_get_methods class_get_method_from_name class_get_element_class class_is_enum
        class_is_valuetype class_value_size field_get_name field_get_flags field_get_offset
        field_get_type field_static_get_value type_get_type method_get_name method_get_flags
        method_get_param_count method_get_param object_get_class array_length string_length
        string_chars runtime_invoke runtime_class_init thread_current
    )
}

pub unsafe extern "C" fn assembly(name: *const c_char) -> Ptr {
    if CStr::from_ptr(name) == c"umamusume.dll" { 3 as Ptr } else { null_mut() }
}
pub unsafe extern "C" fn instance() -> Ptr {
    4 as Ptr
}
pub unsafe extern "C" fn interceptor(hachimi: Ptr) -> Ptr {
    assert_eq!(hachimi, 4 as Ptr);
    5 as Ptr
}
/// Nothing can be hooked, as if another plugin had been faster.
pub static NO_HOOKS: AtomicBool = AtomicBool::new(false);

pub unsafe extern "C" fn hook(interceptor: Ptr, original: Ptr, replacement: Ptr) -> Ptr {
    assert_eq!(interceptor, 5 as Ptr);
    if NO_HOOKS.load(SeqCst) {
        return null_mut();
    }
    let mut hooks = HOOKS.lock().unwrap();
    hooks.get_or_insert_default().insert(original as usize, replacement as usize);
    original
}

pub fn hook_count() -> usize {
    HOOKS.lock().unwrap().as_ref().map_or(0, HashMap::len)
}

// ---- The game ----

/// Where a call to this function ends up.
fn target(function: usize) -> usize {
    HOOKS.lock().unwrap().as_ref().and_then(|h| h.get(&function).copied()).unwrap_or(function)
}

/// The last thing that Unity passes to every method is the method itself.
const METHOD: Ptr = 0x1234 as Ptr;

unsafe extern "C-unwind" fn get_race_info(method: Ptr) -> Ptr {
    assert!(!method.is_null());
    RACE.load(SeqCst)
}
unsafe extern "C-unwind" fn create_race_info(load_info: Ptr, method: Ptr) {
    assert_eq!(method, METHOD);
    let next = *load_info.byte_add(24).cast::<Ptr>();
    if next.is_null() {
        // Methods of the game may throw.
        std::panic::resume_unwind(Box::new("an exception of the game"));
    }
    RACE.store(next, SeqCst);
}
unsafe extern "C-unwind" fn set_trained_chara_data(_trained: Ptr, method: Ptr) {
    assert_eq!(method, METHOD);
}
#[allow(clippy::too_many_arguments)]
unsafe extern "C-unwind" fn start_race(
    number: i32,
    room: Ptr,
    users: Ptr,
    horses: Ptr,
    _trained: Ptr,
    state: i32,
    replay: bool,
    method: Ptr,
) {
    // Also shows that the arguments on the stack get through.
    assert_eq!((number, room, users, horses), (3, 11 as Ptr, 12 as Ptr, 13 as Ptr));
    assert_eq!((state, replay, method), (-5, true, METHOD));
}
unsafe extern "C-unwind" fn team_result(this: Ptr, _response: Ptr, number: i32, method: Ptr) {
    assert_eq!((this, number, method), (14 as Ptr, 7, METHOD));
}
unsafe fn trained_chara_data(accessor: Ptr, arguments: *mut Ptr) -> Ptr {
    assert_eq!(*accessor.cast::<Ptr>(), class("Accessor").cast());
    let owner = *(*arguments).cast::<i64>();
    let number = *(*arguments.add(1)).cast::<i32>();
    assert!(owner >= 1000);
    let all = TRAINED.get();
    if all.is_null() { null_mut() } else { (*all).get(&number).copied().unwrap_or(null_mut()) }
}

unsafe fn add_method(
    class: *mut Class,
    name: &str,
    address: usize,
    flags: u32,
    parameters: Vec<Type>,
) -> *mut Method {
    let name = CString::new(name).unwrap();
    let method =
        Box::into_raw(Box::new(Method { address, name, flags, parameters, invoke: None }));
    (*class).methods.push(method);
    method
}

/// Sets up the classes that the plugin looks for.
pub fn prepare(champions_example: &Value) {
    unsafe {
        let object = |class| Type { kind: 0x12, class };
        let trained = trained_charas(champions_example);
        let samples: Vec<&Value> = trained.iter().map(|(_, t)| t).collect();
        let trained = array_class(class_for("TrainedChara", &samples));

        let race_info = get_race_info as *const () as usize;
        let get = add_method(class("RaceManager"), "get_RaceInfo", race_info, STATIC, vec![]);
        (*get).invoke = Some(|_, _| RACE.load(SeqCst));
        let create = create_race_info as *const () as usize;
        let load_info = class("LoadRaceInfo");
        add_method(class("RaceInitializer"), "CreateRaceInfo", create, STATIC, vec![object(load_info)]);
        let accessor = class("Accessor");
        add_field(load_info, "<TrainedCharaDataAccessor>k__BackingField", 0, object(accessor), 8);
        add_field(load_info, "next", 0, Type { kind: 0x18, class: null_mut() }, 8);
        // Asked with an owner and a number.
        let get = add_method(accessor, "GetTrainedCharaData", 1, 0, vec![LONG, INT]);
        (*get).invoke = Some(trained_chara_data);

        prepare_manager();
        let set = set_trained_chara_data as *const () as usize;
        let util = class("RaceUtil");
        add_method(util, "SetTrainedCharaData", 1, STATIC, vec![INT]);
        add_method(util, "SetTrainedCharaData", set, STATIC, vec![object(trained)]);
        let start = start_race as *const () as usize;
        let other = || object(class("Other"));
        let parameters = vec![INT, other(), other(), other(), object(trained), INT, INT];
        add_method(class("ChampionsLobbyViewController"), "StartRace", start, STATIC, parameters);
        let result = team_result as *const () as usize;
        class("PartsTeamStadiumResultItem");
        let parameters = vec![object(class("CommonResponse")), INT];
        add_method(class("TeamStadiumResultInfo"), ".ctor", result, 0, parameters);
    }
}

/// `RaceManager` and what leads from it to the clock.
unsafe fn prepare_manager() {
    let object = |class| Type { kind: 0x12, class };
    let base = class("Object");
    add_field(base, "m_CachedPtr", 0, Type { kind: 0x18, class: null_mut() }, 8);
    let singleton = class("MonoSingleton`1");
    let manager = class("RaceManager");
    add_field(singleton, "_other", STATIC, object(base), 8);
    add_field(singleton, "_instance", STATIC, object(manager), 8);
    (*singleton).parent = base;
    (*manager).parent = singleton;
    let (runners, replay) = (class("RaceHorseManagerBase"), class("RaceSimulateReader"));
    (*manager).size = 24;
    add_field(manager, "_horseManager", 0, object(runners), 8);
    let runners_replay = class("RaceHorseManagerReplay");
    (*runners_replay).parent = runners;
    add_field(runners_replay, "_reader", 0, object(replay), 8);
    add_field(replay, "_curTime", 0, Type { kind: 0x0c, class: null_mut() }, 4);
    let playing = class("RaceManagerReplayBase");
    (*playing).parent = manager;
    (*playing).size = (*manager).size;
    let state = add_method(playing, "get_State", 1, 0, vec![]);
    (*state).invoke = Some(race_state);
    let created = add_method(manager, "get_Instance", 1, STATIC, vec![]);
    // Would create one in some games. The plugin has to find the field.
    (*created).invoke = None;
}

unsafe fn race_state(manager: Ptr, _arguments: *mut Ptr) -> Ptr {
    assert_eq!(manager, MANAGER.load(SeqCst));
    ASKED.fetch_add(1, SeqCst);
    let boxed = memory(24);
    boxed.byte_add(16).cast::<i32>().write(STATE.load(SeqCst));
    boxed
}

/// Sets the clock of the race and its state. 4 means that the umas are running.
pub fn set_clock(time: f32, state: i32) {
    unsafe {
        let mut manager = MANAGER.load(SeqCst);
        if manager.is_null() {
            let object = |class: *mut Class| {
                let object = memory((*class).size);
                object.cast::<Ptr>().write(class.cast());
                object
            };
            manager = object(class("RaceManagerReplayBase"));
            let runners = object(class("RaceHorseManagerReplay"));
            manager.byte_add(16).cast::<usize>().write(0x7777);
            manager.byte_add(24).cast::<Ptr>().write(runners);
            runners.byte_add(16).cast::<Ptr>().write(object(class("RaceSimulateReader")));
        }
        let runners = *manager.byte_add(24).cast::<Ptr>();
        let replay = *runners.byte_add(16).cast::<Ptr>();
        replay.byte_add(16).cast::<f32>().write(time);
        STATE.store(state, SeqCst);
        MANAGER.store(manager, SeqCst);
    }
}

/// Leaves the race. The managed part of the manager stays around in Unity.
pub fn leave_race() {
    let manager = MANAGER.load(SeqCst);
    if !manager.is_null() {
        unsafe { manager.byte_add(16).cast::<usize>().write(0) };
    }
}

/// The data of all umas in the race that have some, in the form the server
/// sends it.
fn trained_charas(race: &Value) -> Vec<(i32, Value)> {
    let runners = race["<RaceHorse>k__BackingField"].as_array().unwrap();
    let convert = |runner: &Value| {
        let trained = &runner["<TrainedCharaData>k__BackingField"];
        let response = &runner["_responseHorseData"];
        let cards = trained["<SupportCardArray>k__BackingField"].as_array()?.iter().map(|c| {
            json!({
                "position": c["<Position>k__BackingField"],
                "support_card_id": c["<SupportCardId>k__BackingField"],
                "limit_break_count": c["<LimitBreakCount>k__BackingField"],
            })
        });
        let parents = trained["<SuccessionCharaList>k__BackingField"]["_items"].as_array()?;
        let parents = parents.iter().map(|p| {
            let factors = p["<FactorDataArray>k__BackingField"].as_array().unwrap().iter();
            let factors = factors.map(|f| json!({"factor_id": f["FactorId"], "level": f["Level"]}));
            json!({
                "position_id": p["_positionId"],
                "card_id": p["<CardId>k__BackingField"],
                "factor_info_array": factors.collect::<Vec<_>>(),
            })
        });
        let number = &response["trained_chara_id"];
        let value = json!({
            "viewer_id": response["viewer_id"], "trained_chara_id": number,
            "support_card_list": cards.collect::<Vec<_>>(),
            "succession_chara_array": parents.collect::<Vec<_>>(),
        });
        Some((number.as_i64()? as i32, value))
    };
    runners.iter().filter_map(convert).collect()
}

/// Where a race gets the training data from.
#[derive(Clone, Copy, PartialEq)]
pub enum Source {
    /// It is part of the race.
    Race,
    /// The accessor that is passed on when the race is set up.
    Accessor,
    /// `ChampionsLobbyViewController.StartRace`, called afterwards.
    Lobby,
    /// `RaceUtil.SetTrainedCharaData`, called before.
    Util,
    Nowhere,
}

/// Plays a race, given a file in horseACT's format.
pub fn play(race: &Value, source: Source) {
    let trained = trained_charas(race);
    let mut plain = race.clone();
    let mut accessible = HashMap::new();
    if source != Source::Race {
        for runner in plain["<RaceHorse>k__BackingField"].as_array_mut().unwrap() {
            let number = runner["_responseHorseData"]["trained_chara_id"].as_i64().unwrap() as i32;
            let data = runner["<TrainedCharaData>k__BackingField"].take();
            if !data.is_null() {
                accessible.insert(number, unsafe { create("TrainedCharaData", &data) });
            }
        }
    }
    unsafe {
        // The classes have to know all fields, so the complete race comes first.
        class_for("RaceInfo", &[race]);
        let next = create("RaceInfo", &plain);
        let info = memory(32);
        info.cast::<Ptr>().write(class("LoadRaceInfo").cast());
        info.byte_add(24).cast::<Ptr>().write(next);
        if source == Source::Accessor {
            TRAINED.set(&accessible);
            let accessor = memory(16);
            accessor.cast::<Ptr>().write(class("Accessor").cast());
            info.byte_add(16).cast::<Ptr>().write(accessor);
        }
        let list: Vec<Value> = trained.into_iter().map(|(_, t)| t).collect();
        let list = array(class("TrainedChara[]"), &list, 0);
        type OneArgument = unsafe extern "C-unwind" fn(Ptr, Ptr);
        if source == Source::Util {
            let set = target(set_trained_chara_data as *const () as usize);
            std::mem::transmute::<usize, OneArgument>(set)(list, METHOD);
        }
        let create = target(create_race_info as *const () as usize);
        std::mem::transmute::<usize, OneArgument>(create)(info, METHOD);
        TRAINED.set(std::ptr::null());
        if source == Source::Lobby {
            type Start =
                unsafe extern "C-unwind" fn(i32, Ptr, Ptr, Ptr, Ptr, i32, bool, Ptr);
            let start = target(start_race as *const () as usize);
            let (a, b, c) = (11 as Ptr, 12 as Ptr, 13 as Ptr);
            std::mem::transmute::<usize, Start>(start)(3, a, b, c, list, -5, true, METHOD);
        }
    }
}

/// Sets up a race and fails. Returns whether the exception got through.
pub fn play_failing() -> bool {
    let result = std::panic::catch_unwind(|| unsafe {
        let info = memory(32);
        info.cast::<Ptr>().write(class("LoadRaceInfo").cast());
        let create = target(create_race_info as *const () as usize);
        std::mem::transmute::<usize, unsafe extern "C-unwind" fn(Ptr, Ptr)>(create)(info, METHOD);
    });
    result.is_err()
}

/// Shows the results of Team Trials, given the answer of the server.
pub fn play_team_trials(response: &Value) {
    unsafe {
        let response = create("CommonResponse", response);
        type Constructor = unsafe extern "C-unwind" fn(Ptr, Ptr, i32, Ptr);
        let constructor = target(team_result as *const () as usize);
        std::mem::transmute::<usize, Constructor>(constructor)(14 as Ptr, response, 7, METHOD);
    }
}
