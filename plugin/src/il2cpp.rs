//! Reads objects of the game, which runs on Unity's IL2CPP.
//!
//! Only the functions that Unity exports for this purpose are used, and nothing
//! in the game is changed. What to read is limited by a [`Plan`], so that no
//! unrelated objects are followed.

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::rc::Rc;

use furlong_core::record::field_name;
use serde_json::{Map, Number, Value};

pub type Ptr = *mut c_void;

/// Size of the header in front of the fields of every object.
const HEADER: usize = 16;
/// Where the elements of an array start.
const ELEMENTS: usize = 32;
const STATIC: u32 = 0x10;
const LITERAL: u32 = 0x40;
/// Longest array that is read. Nothing in a race comes close.
const MAX_LENGTH: usize = 4096;

macro_rules! functions {
    ($($name:ident($($arg:ty),*) $(-> $result:ty)?;)*) => {
        /// Unity's functions, without the `il2cpp_` in front of their names.
        #[derive(Clone, Copy)]
        pub struct Functions { $($name: unsafe extern "C" fn($($arg),*) $(-> $result)?,)* }

        impl Functions {
            /// # Safety
            /// `resolve` must return Unity's function of that name, or null.
            pub unsafe fn load(resolve: impl Fn(&CStr) -> Ptr) -> Result<Self, String> {
                Ok(Self { $($name: {
                    let name = concat!("il2cpp_", stringify!($name), "\0");
                    let name = CStr::from_bytes_with_nul(name.as_bytes()).map_err(|e| e.to_string())?;
                    let pointer = resolve(name);
                    if pointer.is_null() {
                        return Err(format!("{} is missing", name.to_string_lossy()));
                    }
                    std::mem::transmute::<Ptr, unsafe extern "C" fn($($arg),*) $(-> $result)?>(pointer)
                },)* })
            }
        }
    };
}

functions! {
    domain_get() -> Ptr;
    thread_attach(Ptr) -> Ptr;
    thread_detach(Ptr);
    thread_current() -> Ptr;
    image_get_class_count(Ptr) -> usize;
    image_get_class(Ptr, usize) -> Ptr;
    class_from_name(Ptr, *const c_char, *const c_char) -> Ptr;
    class_from_type(Ptr) -> Ptr;
    class_get_name(Ptr) -> *const c_char;
    class_get_parent(Ptr) -> Ptr;
    class_get_fields(Ptr, *mut Ptr) -> Ptr;
    class_get_methods(Ptr, *mut Ptr) -> Ptr;
    class_get_method_from_name(Ptr, *const c_char, i32) -> Ptr;
    class_get_element_class(Ptr) -> Ptr;
    class_is_enum(Ptr) -> bool;
    class_is_valuetype(Ptr) -> bool;
    class_value_size(Ptr, *mut u32) -> i32;
    field_get_name(Ptr) -> *const c_char;
    field_get_flags(Ptr) -> u32;
    field_get_offset(Ptr) -> usize;
    field_get_type(Ptr) -> Ptr;
    field_static_get_value(Ptr, Ptr);
    type_get_type(Ptr) -> i32;
    method_get_name(Ptr) -> *const c_char;
    method_get_flags(Ptr, *mut u32) -> u32;
    method_get_param_count(Ptr) -> u32;
    method_get_param(Ptr, u32) -> Ptr;
    object_get_class(Ptr) -> Ptr;
    array_length(Ptr) -> u32;
    string_length(Ptr) -> i32;
    string_chars(Ptr) -> *const u16;
    runtime_class_init(Ptr);
    runtime_invoke(Ptr, Ptr, *mut Ptr, *mut Ptr) -> Ptr;
}

/// A method and where the parameter of interest is found among the arguments.
#[derive(Clone, Copy)]
pub struct Method {
    pub info: Ptr,
    pub address: usize,
    pub argument: usize,
}

unsafe fn text(pointer: *const c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    CStr::from_ptr(pointer).to_string_lossy().into_owned()
}

/// The compiled function of a method. It is the first entry of the structure.
unsafe fn address(method: Ptr) -> usize {
    if method.is_null() { 0 } else { *method.cast::<usize>() }
}

impl Functions {
    /// Runs `work` while Unity knows this thread.
    ///
    /// # Safety
    /// Not for threads that belong to the game.
    pub unsafe fn attached<T>(&self, work: impl FnOnce() -> T) -> T {
        let thread = (self.thread_attach)((self.domain_get)());
        let result = work();
        if !thread.is_null() {
            (self.thread_detach)(thread);
        }
        result
    }

    /// Makes the current thread known to Unity until it ends.
    #[cfg(target_os = "android")]
    pub unsafe fn attach_for_good(&self) -> bool {
        !(self.thread_attach)((self.domain_get)()).is_null()
    }

    pub unsafe fn class(&self, image: Ptr, namespace: &CStr, name: &CStr) -> Option<Ptr> {
        let class = (self.class_from_name)(image, namespace.as_ptr(), name.as_ptr());
        (!class.is_null()).then_some(class)
    }

    pub unsafe fn class_name(&self, class: Ptr) -> String {
        text((self.class_get_name)(class))
    }

    /// All classes whose name contains `part`.
    pub unsafe fn classes(&self, image: Ptr, part: &str) -> Vec<Ptr> {
        (0..(self.image_get_class_count)(image))
            .map(|i| (self.image_get_class)(image, i))
            .filter(|class| !class.is_null() && self.class_name(*class).contains(part))
            .collect()
    }

    /// Finds a method of the class or one that it inherits.
    pub unsafe fn method(&self, class: Ptr, name: &CStr, parameters: i32) -> Option<Method> {
        let mut current = class;
        while !current.is_null() {
            let info = (self.class_get_method_from_name)(current, name.as_ptr(), parameters);
            let address = address(info);
            if address != 0 {
                return Some(Method { info, address, argument: self.first_parameter(info) });
            }
            current = (self.class_get_parent)(current);
        }
        None
    }

    /// Methods that are not static get their object in front of the parameters.
    unsafe fn first_parameter(&self, info: Ptr) -> usize {
        usize::from((self.method_get_flags)(info, &mut 0) & STATIC == 0)
    }

    /// Finds a method by its name and that of the type of one parameter.
    pub unsafe fn method_with(&self, class: Ptr, name: &str, parameter: &str) -> Option<Method> {
        let mut position = std::ptr::null_mut();
        loop {
            let info = (self.class_get_methods)(class, &mut position);
            if info.is_null() {
                return None;
            }
            if text((self.method_get_name)(info)) != name {
                continue;
            }
            let found = (0..(self.method_get_param_count)(info)).find(|&i| {
                let class = (self.class_from_type)((self.method_get_param)(info, i));
                !class.is_null() && self.class_name(class) == parameter
            });
            let (Some(index), address @ 1..) = (found, address(info)) else { continue };
            let argument = index as usize + self.first_parameter(info);
            return Some(Method { info, address, argument });
        }
    }

    /// Calls a method of an object. `None` if it does not exist, throws or
    /// returns null.
    ///
    /// # Safety
    /// The arguments must have the types that the method expects.
    pub unsafe fn invoke(&self, object: Ptr, name: &CStr, arguments: &mut [Ptr]) -> Option<Ptr> {
        let class = (self.object_get_class)(object);
        let method = self.method(class, name, arguments.len() as i32)?;
        self.call(method, object, arguments)
    }

    /// Like [`Self::invoke`], for a known method. Those that are static get no
    /// object.
    ///
    /// # Safety
    /// See [`Self::invoke`].
    pub unsafe fn call(&self, method: Method, object: Ptr, arguments: &mut [Ptr]) -> Option<Ptr> {
        let mut exception = std::ptr::null_mut();
        let result =
            (self.runtime_invoke)(method.info, object, arguments.as_mut_ptr(), &mut exception);
        (exception.is_null() && !result.is_null()).then_some(result)
    }

    /// Whether Unity knows the current thread.
    pub unsafe fn knows_thread(&self) -> bool {
        !(self.thread_current)().is_null()
    }

    /// The number in a boxed enumeration or `int`.
    pub unsafe fn unboxed_i32(&self, boxed: Ptr) -> i32 {
        *boxed.byte_add(HEADER).cast::<i32>()
    }

    /// Finds a static field that holds an object of the class `value`, in `class`
    /// or one that it inherits from.
    pub unsafe fn static_field(&self, class: Ptr, value: Ptr) -> Option<Ptr> {
        let mut current = class;
        while !current.is_null() {
            let mut position = std::ptr::null_mut();
            loop {
                let field = (self.class_get_fields)(current, &mut position);
                if field.is_null() {
                    break;
                }
                // Those that differ between threads have no usual offset.
                let usual = (self.field_get_offset)(field) < 0x10_0000;
                let is_static = (self.field_get_flags)(field) & (STATIC | LITERAL) == STATIC;
                if usual
                    && is_static
                    && (self.class_from_type)((self.field_get_type)(field)) == value
                {
                    // Static fields only exist after this.
                    (self.runtime_class_init)(current);
                    return Some(field);
                }
            }
            current = (self.class_get_parent)(current);
        }
        None
    }

    /// The object in a field from [`Self::static_field`], or null.
    pub unsafe fn static_object(&self, field: Ptr) -> Ptr {
        let mut object: Ptr = std::ptr::null_mut();
        (self.field_static_get_value)(field, (&raw mut object).cast());
        object
    }
}

/// What to read of an object. Numbers, texts and other plain values are always
/// included.
pub enum Plan {
    /// Only plain values.
    Values,
    /// Also these fields, by their cleaned names.
    Fields(&'static [(&'static str, Plan)]),
    /// Everything, down to this many levels. For data from the server, which
    /// contains nothing else.
    Everything(u8),
}

impl Plan {
    /// The plan for a field, or `None` to leave it out.
    fn field(&self, name: &str) -> Option<&Plan> {
        const NEXT: [Plan; 8] = [
            Plan::Values,
            Plan::Everything(1),
            Plan::Everything(2),
            Plan::Everything(3),
            Plan::Everything(4),
            Plan::Everything(5),
            Plan::Everything(6),
            Plan::Everything(7),
        ];
        match self {
            Plan::Values => None,
            Plan::Fields(fields) => fields.iter().find(|f| f.0 == name).map(|f| &f.1),
            Plan::Everything(levels) => {
                const { &NEXT }.get(usize::from(levels.checked_sub(1)?).min(NEXT.len() - 1))
            }
        }
    }
}

struct Field {
    raw: String,
    name: String,
    offset: usize,
    kind: Kind,
}

/// How a value is stored.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Bool,
    Signed(u8),
    Unsigned(u8),
    Float,
    Double,
    /// A pointer to an object.
    Object,
    /// Fields in place, of this class.
    Struct(Ptr),
    Enum(Ptr),
    Unknown,
}

/// Reads objects. Remembers the classes it has seen.
pub struct Reader {
    functions: Functions,
    fields: HashMap<Ptr, Rc<[Field]>>,
    enums: HashMap<Ptr, Rc<[(i64, String)]>>,
}

impl Reader {
    pub fn new(functions: Functions) -> Self {
        Self { functions, fields: HashMap::new(), enums: HashMap::new() }
    }

    unsafe fn kind(&self, field_type: Ptr) -> Kind {
        let object = || {
            let class = (self.functions.class_from_type)(field_type);
            if class.is_null() { Kind::Unknown } else { self.kind_of_class(class) }
        };
        // The numbers are from the .NET standard (ECMA-335, II.23.1.16).
        match (self.functions.type_get_type)(field_type) {
            0x02 => Kind::Bool,
            0x03 => Kind::Unsigned(2),
            0x04 => Kind::Signed(1),
            0x05 => Kind::Unsigned(1),
            0x06 => Kind::Signed(2),
            0x07 => Kind::Unsigned(2),
            0x08 => Kind::Signed(4),
            0x09 => Kind::Unsigned(4),
            0x0a => Kind::Signed(8),
            0x0b => Kind::Unsigned(8),
            0x0c => Kind::Float,
            0x0d => Kind::Double,
            0x0e | 0x12 | 0x14 | 0x1c | 0x1d => Kind::Object,
            // Structures and enumerations, and generic types of any kind.
            0x11 | 0x15 => object(),
            _ => Kind::Unknown,
        }
    }

    unsafe fn kind_of_class(&self, class: Ptr) -> Kind {
        if !(self.functions.class_is_valuetype)(class) {
            return Kind::Object;
        }
        if (self.functions.class_is_enum)(class) {
            return Kind::Enum(class);
        }
        match self.functions.class_name(class).as_str() {
            "Boolean" => Kind::Bool,
            "SByte" => Kind::Signed(1),
            "Byte" => Kind::Unsigned(1),
            "Int16" => Kind::Signed(2),
            "UInt16" | "Char" => Kind::Unsigned(2),
            "Int32" => Kind::Signed(4),
            "UInt32" => Kind::Unsigned(4),
            "Int64" => Kind::Signed(8),
            "UInt64" => Kind::Unsigned(8),
            "Single" => Kind::Float,
            "Double" => Kind::Double,
            _ => Kind::Struct(class),
        }
    }

    /// Fields of the class and those it inherits.
    unsafe fn fields(&mut self, class: Ptr) -> Rc<[Field]> {
        if let Some(fields) = self.fields.get(&class) {
            return fields.clone();
        }
        let functions = self.functions;
        let mut fields = Vec::new();
        let mut current = class;
        while !current.is_null() {
            let mut position = std::ptr::null_mut();
            loop {
                let field = (functions.class_get_fields)(current, &mut position);
                if field.is_null() {
                    break;
                }
                if (functions.field_get_flags)(field) & STATIC != 0 {
                    continue;
                }
                let raw = text((functions.field_get_name)(field));
                fields.push(Field {
                    name: field_name(&raw),
                    raw,
                    offset: (functions.field_get_offset)(field),
                    kind: self.kind((functions.field_get_type)(field)),
                });
            }
            current = (functions.class_get_parent)(current);
        }
        let fields: Rc<[Field]> = fields.into();
        self.fields.insert(class, fields.clone());
        fields
    }

    unsafe fn enum_names(&mut self, class: Ptr) -> Rc<[(i64, String)]> {
        if let Some(names) = self.enums.get(&class) {
            return names.clone();
        }
        let functions = self.functions;
        let size = (functions.class_value_size)(class, &mut 0);
        let mut names = Vec::new();
        let mut position = std::ptr::null_mut();
        loop {
            let field = (functions.class_get_fields)(class, &mut position);
            if field.is_null() {
                break;
            }
            if (functions.field_get_flags)(field) & LITERAL == 0 {
                continue;
            }
            let mut buffer = 0_i64;
            (functions.field_static_get_value)(field, (&raw mut buffer).cast());
            let value = read_integer((&raw const buffer).cast(), size);
            names.push((value, text((functions.field_get_name)(field))));
        }
        let names: Rc<[(i64, String)]> = names.into();
        self.enums.insert(class, names.clone());
        names
    }

    /// Finds a field that holds an object. Null if it is empty.
    ///
    /// # Safety
    /// `object` must be an object of the game that is still in use.
    pub unsafe fn object_field(&mut self, object: Ptr, name: &str) -> Ptr {
        if object.is_null() {
            return object;
        }
        let fields = self.fields((self.functions.object_get_class)(object));
        fields
            .iter()
            .find(|f| f.name == name && f.kind == Kind::Object)
            .map_or(std::ptr::null_mut(), |f| *object.byte_add(f.offset).cast::<Ptr>())
    }

    /// # Safety
    /// See [`Self::object_field`].
    pub unsafe fn integer_field(&mut self, object: Ptr, name: &str) -> Option<i64> {
        if object.is_null() {
            return None;
        }
        let fields = self.fields((self.functions.object_get_class)(object));
        let field = fields.iter().find(|f| f.name == name)?;
        self.value(object.byte_add(field.offset).cast(), field.kind, &Plan::Values)?.as_i64()
    }

    /// # Safety
    /// See [`Self::object_field`].
    pub unsafe fn float_field(&mut self, object: Ptr, name: &str) -> Option<f64> {
        if object.is_null() {
            return None;
        }
        let fields = self.fields((self.functions.object_get_class)(object));
        let field = fields.iter().find(|f| f.name == name)?;
        self.value(object.byte_add(field.offset).cast(), field.kind, &Plan::Values)?.as_f64()
    }

    /// Reads a field that holds a plain address.
    ///
    /// # Safety
    /// See [`Self::object_field`]. The field must have the size of a pointer.
    pub unsafe fn pointer_field(&mut self, object: Ptr, name: &str) -> Option<usize> {
        let fields = self.fields((self.functions.object_get_class)(object));
        let field = fields.iter().find(|f| f.raw == name)?;
        Some(*object.byte_add(field.offset).cast::<usize>())
    }

    /// # Safety
    /// `array` must be null or an array of objects.
    pub unsafe fn elements(&self, array: Ptr) -> Vec<Ptr> {
        if array.is_null() {
            return Vec::new();
        }
        let length = ((self.functions.array_length)(array) as usize).min(MAX_LENGTH);
        let first = array.byte_add(ELEMENTS).cast::<Ptr>();
        (0..length).map(|i| *first.add(i)).collect()
    }

    /// # Safety
    /// See [`Self::object_field`].
    pub unsafe fn read(&mut self, object: Ptr, plan: &Plan) -> Value {
        if object.is_null() {
            return Value::Null;
        }
        let class = (self.functions.object_get_class)(object);
        let name = self.functions.class_name(class);
        if name == "String" {
            return self.string(object);
        }
        if name.ends_with("[]") {
            return self.array(object, class, usize::MAX, plan);
        }
        if name.starts_with("List`") {
            // An array with room to grow, and the number of places in use.
            let items = self.object_field(object, "items");
            let size = self.integer_field(object, "size").unwrap_or(0).max(0) as usize;
            if items.is_null() {
                return Value::Array(Vec::new());
            }
            let class = (self.functions.object_get_class)(items);
            return self.array(items, class, size, plan);
        }
        Value::Object(self.map(object.cast(), class, 0, plan))
    }

    unsafe fn string(&self, object: Ptr) -> Value {
        let length = (self.functions.string_length)(object).max(0) as usize;
        let start = (self.functions.string_chars)(object);
        if length == 0 || start.is_null() {
            return Value::String(String::new());
        }
        Value::String(String::from_utf16_lossy(std::slice::from_raw_parts(start, length)))
    }

    unsafe fn array(&mut self, array: Ptr, class: Ptr, used: usize, plan: &Plan) -> Value {
        let element = (self.functions.class_get_element_class)(class);
        if element.is_null() {
            return Value::Null;
        }
        let kind = self.kind_of_class(element);
        let stride = if kind == Kind::Object {
            size_of::<Ptr>()
        } else {
            (self.functions.class_value_size)(element, &mut 0).max(0) as usize
        };
        let length = (self.functions.array_length)(array) as usize;
        let start = array.byte_add(ELEMENTS).cast::<u8>();
        let values = (0..length.min(used).min(MAX_LENGTH))
            .map(|i| self.value(start.add(i * stride), kind, plan).unwrap_or(Value::Null));
        Value::Array(values.collect())
    }

    /// `shift` is what the offsets include but the data does not have.
    unsafe fn map(
        &mut self,
        data: *const u8,
        class: Ptr,
        shift: usize,
        plan: &Plan,
    ) -> Map<String, Value> {
        let mut map = Map::new();
        for field in self.fields(class).iter() {
            // The ids of other players are nobody's business.
            if field.name.is_empty()
                || field.name.contains("viewer_id")
                || field.name.to_lowercase().contains("viewerid")
                || field.offset < shift
                || map.contains_key(&field.name)
            {
                continue;
            }
            let at = data.add(field.offset - shift);
            let value = if matches!(field.kind, Kind::Object | Kind::Struct(_)) {
                let known = plan.field(&field.name);
                if known.is_none() && !self.is_plain(at, field.kind) {
                    continue;
                }
                self.value(at, field.kind, known.unwrap_or(&Plan::Values))
            } else {
                self.value(at, field.kind, plan)
            };
            if let Some(value) = value {
                map.insert(field.name.clone(), value);
            }
        }
        map
    }

    /// Texts and protected numbers, which count as plain values.
    unsafe fn is_plain(&self, at: *const u8, kind: Kind) -> bool {
        match kind {
            Kind::Object => {
                let object = *at.cast::<Ptr>();
                !object.is_null()
                    && self.functions.class_name((self.functions.object_get_class)(object))
                        == "String"
            }
            Kind::Struct(class) => self.functions.class_name(class).starts_with("Obscured"),
            _ => true,
        }
    }

    /// Reads what is stored at an address. `None` if it cannot be read.
    unsafe fn value(&mut self, at: *const u8, kind: Kind, plan: &Plan) -> Option<Value> {
        Some(match kind {
            Kind::Bool => Value::Bool(*at != 0),
            Kind::Signed(size) => read_integer(at, i32::from(size)).into(),
            Kind::Unsigned(1) => (*at).into(),
            Kind::Unsigned(2) => at.cast::<u16>().read_unaligned().into(),
            Kind::Unsigned(4) => at.cast::<u32>().read_unaligned().into(),
            Kind::Unsigned(_) => at.cast::<u64>().read_unaligned().into(),
            Kind::Float => float(at.cast::<f32>().read_unaligned().into()),
            Kind::Double => float(at.cast::<f64>().read_unaligned()),
            Kind::Object => self.read(at.cast::<Ptr>().read_unaligned(), plan),
            Kind::Enum(class) => {
                let size = (self.functions.class_value_size)(class, &mut 0);
                let value = read_integer(at, size);
                let names = self.enum_names(class);
                match names.iter().find(|(v, _)| *v == value) {
                    Some((_, name)) => Value::String(name.clone()),
                    None => value.into(),
                }
            }
            Kind::Struct(class) => {
                let name = self.functions.class_name(class);
                if name.starts_with("Obscured") {
                    return self.obscured(at, class, &name);
                }
                // Offsets count from the start of an object around the data.
                Value::Object(self.map(at, class, HEADER, plan))
            }
            Kind::Unknown => return None,
        })
    }

    /// Numbers that the game keeps scrambled in memory, next to their key.
    unsafe fn obscured(&mut self, at: *const u8, class: Ptr, name: &str) -> Option<Value> {
        let fields = self.fields(class);
        let find = |raw: &str| {
            let field = fields.iter().find(|f| f.raw == raw)?;
            Some(at.add(field.offset.checked_sub(HEADER)?))
        };
        let (hidden, key) = (find("hiddenValue")?, find("currentCryptoKey")?);
        let short = || {
            hidden.cast::<u32>().read_unaligned() ^ key.cast::<u32>().read_unaligned()
        };
        let long = || {
            hidden.cast::<u64>().read_unaligned() ^ key.cast::<u64>().read_unaligned()
        };
        Some(match name {
            "ObscuredInt" => (short() as i32).into(),
            "ObscuredUInt" => short().into(),
            "ObscuredLong" => (long() as i64).into(),
            "ObscuredULong" => long().into(),
            "ObscuredFloat" => float(f32::from_bits(short()).into()),
            "ObscuredDouble" => float(f64::from_bits(long())),
            _ => return None,
        })
    }
}

fn float(value: f64) -> Value {
    Number::from_f64(value).map_or(Value::Null, Value::Number)
}

unsafe fn read_integer(at: *const u8, size: i32) -> i64 {
    match size {
        1 => at.cast::<i8>().read_unaligned().into(),
        2 => at.cast::<i16>().read_unaligned().into(),
        8 => at.cast::<i64>().read_unaligned(),
        _ => at.cast::<i32>().read_unaligned().into(),
    }
}
