//! Mouse and keyboard, taken from the game's message queue.
//!
//! A message hook on the game's window thread sees every message before the
//! window does. Messages meant for the interface are emptied there, so neither
//! the game nor Hachimi Edge reacts to them.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU16, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};

use egui::{pos2, vec2, Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUTHEADER, RID_HEADER, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::clipboard;
use crate::clock;

/// Tells our own empty messages from others.
const TICK: usize = 0x48_41_4b_55;

/// What the hook has collected since the last frame.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Input {
    Key { code: u16, pressed: bool, repeat: bool, modifiers: Modifiers },
    /// One UTF-16 unit.
    Char(u16),
    /// Position in pixels of the client area.
    Button { button: PointerButton, pressed: bool, x: i32, y: i32, modifiers: Modifiers },
    /// In notches.
    Wheel { x: f32, y: f32, modifiers: Modifiers },
}

/// Keys and buttons that went down in the interface or in the game. Whoever got
/// the press also gets the release.
#[derive(Default)]
struct Held {
    ours: Vec<PointerButton>,
    game: Vec<PointerButton>,
    keys: Vec<u16>,
    /// Text follows a key press that was ours.
    text: bool,
}

pub struct Shared {
    window: AtomicIsize,
    open: AtomicBool,
    toggle: AtomicBool,
    toggle_key: AtomicU16,
    toggle_hud: AtomicBool,
    hud_key: AtomicU16,
    /// The pointer was over the interface in the last frame, popups included.
    over: AtomicBool,
    keyboard: AtomicBool,
    /// Left, top, right, bottom of the window in pixels of the client area.
    area: [AtomicI32; 4],
    queue: Mutex<Vec<Input>>,
    held: Mutex<Held>,
}

pub static SHARED: Shared = Shared::new();

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What the interface wants, updated after every frame.
pub struct Wants {
    pub open: bool,
    pub pointer: bool,
    pub keyboard: bool,
    pub toggle_key: u16,
    pub hud_key: u16,
    pub area: Option<Rect>,
}

impl Shared {
    const fn new() -> Self {
        Self {
            window: AtomicIsize::new(0),
            open: AtomicBool::new(false),
            toggle: AtomicBool::new(false),
            toggle_key: AtomicU16::new(0),
            toggle_hud: AtomicBool::new(false),
            hud_key: AtomicU16::new(0),
            over: AtomicBool::new(false),
            keyboard: AtomicBool::new(false),
            area: [const { AtomicI32::new(0) }; 4],
            queue: Mutex::new(Vec::new()),
            held: Mutex::new(Held { ours: Vec::new(), game: Vec::new(), keys: Vec::new(), text: false }),
        }
    }

    pub fn request_toggle(&self) {
        self.toggle.store(true, Relaxed);
    }

    pub fn take_toggle(&self) -> bool {
        self.toggle.swap(false, Relaxed)
    }

    /// Whether the key for the overlay was pressed since the last call.
    pub fn take_hud_toggle(&self) -> bool {
        self.toggle_hud.swap(false, Relaxed)
    }

    pub fn update(&self, wants: &Wants) {
        self.open.store(wants.open, Relaxed);
        self.over.store(wants.open && wants.pointer, Relaxed);
        self.keyboard.store(wants.open && wants.keyboard, Relaxed);
        self.toggle_key.store(wants.toggle_key, Relaxed);
        self.hud_key.store(wants.hud_key, Relaxed);
        let area = wants.area.filter(|_| wants.open).unwrap_or(Rect::ZERO);
        let sides = [area.left(), area.top(), area.right(), area.bottom()];
        for (to, from) in self.area.iter().zip(sides) {
            to.store(from as i32, Relaxed);
        }
    }

    /// Lets go of everything, for when the window closes or loses the focus.
    pub fn release_all(&self) {
        let mut held = lock(&self.held);
        let mut queue = lock(&self.queue);
        let modifiers = Modifiers::NONE;
        held.game.clear();
        for button in held.ours.drain(..) {
            queue.push(Input::Button { button, pressed: false, x: -1, y: -1, modifiers });
        }
        // Their releases still have to be kept from the game, so they stay in
        // `held.keys` until then.
        for &code in &held.keys {
            queue.push(Input::Key { code, pressed: false, repeat: false, modifiers });
        }
    }

    /// Whether the pointer belongs to the interface at this position.
    fn pointer_is_ours(&self, held: &Held, at: Option<(i32, i32)>) -> bool {
        if !held.ours.is_empty() {
            return true;
        }
        if !held.game.is_empty() || !self.open.load(Relaxed) {
            return false;
        }
        let side = |i: usize| self.area[i].load(Relaxed);
        let inside = at.is_some_and(|(x, y)| {
            (side(0)..side(2)).contains(&x) && (side(1)..side(3)).contains(&y)
        });
        inside || self.over.load(Relaxed)
    }

    /// Handles a message. Returns whether to keep it from the game.
    fn message(&self, message: u32, wparam: usize, lparam: isize, modifiers: Modifiers) -> bool {
        let open = self.open.load(Relaxed);
        let mut held = lock(&self.held);
        match message {
            WM_KEYDOWN => {
                let code = wparam as u16;
                let repeat = lparam & (1 << 30) != 0;
                let hotkey = [(&self.toggle_key, &self.toggle), (&self.hud_key, &self.toggle_hud)]
                    .into_iter()
                    .find(|(key, _)| code != 0 && code == key.load(Relaxed));
                if let Some((_, pressed)) = hotkey {
                    if !repeat {
                        pressed.store(true, Relaxed);
                    }
                    if !held.keys.contains(&code) {
                        held.keys.push(code);
                    }
                    held.text = false;
                    return true;
                }
                held.text = open && self.keyboard.load(Relaxed);
                if !held.text {
                    return false;
                }
                if !held.keys.contains(&code) {
                    held.keys.push(code);
                }
                lock(&self.queue).push(Input::Key { code, pressed: true, repeat, modifiers });
                true
            }
            WM_KEYUP => {
                let code = wparam as u16;
                let Some(at) = held.keys.iter().position(|&key| key == code) else { return false };
                held.keys.swap_remove(at);
                lock(&self.queue).push(Input::Key { code, pressed: false, repeat: false, modifiers });
                true
            }
            WM_CHAR => {
                if held.text {
                    lock(&self.queue).push(Input::Char(wparam as u16));
                }
                held.text
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONDBLCLK
            | WM_MBUTTONDOWN | WM_MBUTTONDBLCLK | WM_XBUTTONDOWN | WM_XBUTTONDBLCLK => {
                let button = button(message, wparam);
                let (x, y) = point(lparam);
                // The release may have been missed.
                held.game.retain(|b| *b != button);
                held.ours.retain(|b| *b != button);
                let ours = self.pointer_is_ours(&held, Some((x, y)));
                let list = if ours { &mut held.ours } else { &mut held.game };
                if !list.contains(&button) {
                    list.push(button);
                }
                if open {
                    // Clicks next to the window close menus and end text input.
                    let press = Input::Button { button, pressed: true, x, y, modifiers };
                    lock(&self.queue).push(press);
                }
                ours
            }
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP => {
                let button = button(message, wparam);
                let (x, y) = point(lparam);
                held.game.retain(|b| *b != button);
                let ours = held.ours.contains(&button);
                held.ours.retain(|b| *b != button);
                if open {
                    let release = Input::Button { button, pressed: false, x, y, modifiers };
                    lock(&self.queue).push(release);
                }
                ours
            }
            WM_MOUSEMOVE => self.pointer_is_ours(&held, Some(point(lparam))),
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                // The position of these is relative to the screen.
                let (x, y) = point(lparam);
                let mut at = POINT { x, y };
                let _ = unsafe { ScreenToClient(self.window(), &mut at) };
                let ours = self.pointer_is_ours(&held, Some((at.x, at.y)));
                if ours {
                    let notches = f32::from((wparam >> 16) as u16 as i16) / WHEEL_DELTA as f32;
                    let (x, y) =
                        if message == WM_MOUSEWHEEL { (0.0, notches) } else { (-notches, 0.0) };
                    lock(&self.queue).push(Input::Wheel { x, y, modifiers });
                }
                ours
            }
            WM_INPUT => match raw_kind(lparam) {
                Some(kind) if kind == RIM_TYPEMOUSE.0 => self.pointer_is_ours(&held, None),
                Some(kind) if kind == RIM_TYPEKEYBOARD.0 => open && self.keyboard.load(Relaxed),
                _ => false,
            },
            _ => false,
        }
    }

    fn window(&self) -> HWND {
        HWND(self.window.load(Relaxed) as *mut _)
    }

    /// Everything since the last call, for egui. `scale` turns client pixels
    /// into points.
    pub fn take_events(&self, scale: egui::Vec2, text: &mut TextInput) -> Vec<Event> {
        let inputs = std::mem::take(&mut *lock(&self.queue));
        let mut events = Vec::new();
        for input in inputs {
            match input {
                Input::Key { code, pressed, repeat, modifiers } => {
                    let shortcut = match code {
                        _ if !pressed || !modifiers.command || modifiers.alt => None,
                        0x43 => Some(Event::Copy),
                        0x58 => Some(Event::Cut),
                        0x56 => clipboard::read(self.window()).map(Event::Paste),
                        _ => None,
                    };
                    if let Some(event) = shortcut {
                        events.push(event);
                    } else if let Some(key) = key(code) {
                        let physical_key = None;
                        events.push(Event::Key { key, physical_key, pressed, repeat, modifiers });
                    }
                }
                Input::Char(unit) => events.extend(text.push(unit).map(Event::Text)),
                Input::Button { button, pressed, x, y, modifiers } => {
                    let pos = position(x, y, scale);
                    if (x, y) != (-1, -1) {
                        events.push(Event::PointerMoved(pos));
                    }
                    events.push(Event::PointerButton { pos, button, pressed, modifiers });
                }
                Input::Wheel { x, y, modifiers } => events.push(Event::MouseWheel {
                    unit: MouseWheelUnit::Line,
                    delta: vec2(x, y),
                    phase: egui::TouchPhase::Move,
                    modifiers,
                }),
            }
        }
        events
    }

    /// Where the pointer is now, or `None` if that is not in the game.
    pub fn pointer(&self, scale: egui::Vec2) -> Option<Pos2> {
        let window = self.window();
        let mut at = POINT::default();
        let mut client = windows::Win32::Foundation::RECT::default();
        unsafe {
            GetCursorPos(&mut at).ok()?;
            ScreenToClient(window, &mut at).ok().ok()?;
            GetClientRect(window, &mut client).ok()?;
        }
        // Dragging may lead out of the window.
        let inside = (0..client.right).contains(&at.x) && (0..client.bottom).contains(&at.y);
        (inside || !lock(&self.held).ours.is_empty()).then(|| position(at.x, at.y, scale))
    }

    /// Has [`clock::tick`] called on the game's thread, by way of a message that
    /// means nothing to anybody else.
    pub fn post_tick(&self) -> bool {
        let window = Some(self.window());
        unsafe { PostMessageW(window, WM_NULL, WPARAM(TICK), LPARAM(0)) }.is_ok()
    }

    /// Starts to watch the messages of the window's thread.
    pub fn attach(&self, window: HWND) -> windows::core::Result<()> {
        self.window.store(window.0 as isize, Relaxed);
        unsafe {
            let thread = GetWindowThreadProcessId(window, None);
            // Stays for the lifetime of the game; plugins are never unloaded.
            SetWindowsHookExW(WH_GETMESSAGE, Some(on_message), None, thread)?;
        }
        Ok(())
    }
}

unsafe extern "system" fn on_message(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // The queue can also be looked at without taking the message out.
    if code == HC_ACTION as i32 && wparam.0 == PM_REMOVE.0 as usize {
        if let Some(message) = (lparam.0 as *mut MSG).as_mut() {
            if message.message == WM_NULL && message.wParam.0 == TICK {
                clock::tick();
            }
            if message.hwnd == SHARED.window() && is_input(message.message) {
                let ours = std::panic::catch_unwind(|| {
                    let (w, l) = (message.wParam.0, message.lParam.0);
                    SHARED.message(message.message, w, l, modifiers())
                });
                if ours.unwrap_or(false) {
                    match message.message {
                        // Normally done by the game. Queues the WM_CHAR.
                        WM_KEYDOWN => {
                            let _ = TranslateMessage(message);
                        }
                        // Lets the system free the data.
                        WM_INPUT => {
                            DefWindowProcW(
                                message.hwnd,
                                WM_INPUT,
                                message.wParam,
                                message.lParam,
                            );
                        }
                        _ => {}
                    }
                    message.message = WM_NULL;
                    message.wParam = WPARAM(0);
                    message.lParam = LPARAM(0);
                }
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

fn is_input(message: u32) -> bool {
    matches!(message, WM_INPUT | WM_KEYDOWN | WM_KEYUP | WM_CHAR)
        || (WM_MOUSEFIRST..=WM_MOUSELAST).contains(&message)
}

fn modifiers() -> Modifiers {
    let down = |key: VIRTUAL_KEY| unsafe { GetKeyState(i32::from(key.0)) } < 0;
    let ctrl = down(VK_CONTROL);
    Modifiers { alt: down(VK_MENU), ctrl, shift: down(VK_SHIFT), mac_cmd: false, command: ctrl }
}

fn raw_kind(lparam: isize) -> Option<u32> {
    let mut header = RAWINPUTHEADER::default();
    let mut size = size_of::<RAWINPUTHEADER>() as u32;
    let read = unsafe {
        GetRawInputData(
            HRAWINPUT(lparam as *mut _),
            RID_HEADER,
            Some((&raw mut header).cast()),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    (read != u32::MAX && read > 0).then_some(header.dwType)
}

fn point(lparam: isize) -> (i32, i32) {
    let half = |value: isize| i32::from(value as u16 as i16);
    (half(lparam), half(lparam >> 16))
}

fn position(x: i32, y: i32, scale: egui::Vec2) -> Pos2 {
    pos2(x as f32 * scale.x, y as f32 * scale.y)
}

fn button(message: u32, wparam: usize) -> PointerButton {
    match message {
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP => PointerButton::Primary,
        WM_RBUTTONDOWN | WM_RBUTTONDBLCLK | WM_RBUTTONUP => PointerButton::Secondary,
        WM_MBUTTONDOWN | WM_MBUTTONDBLCLK | WM_MBUTTONUP => PointerButton::Middle,
        _ if (wparam >> 16) & 1 != 0 => PointerButton::Extra1,
        _ => PointerButton::Extra2,
    }
}

fn key(code: u16) -> Option<Key> {
    Some(match VIRTUAL_KEY(code) {
        VK_LEFT => Key::ArrowLeft,
        VK_RIGHT => Key::ArrowRight,
        VK_UP => Key::ArrowUp,
        VK_DOWN => Key::ArrowDown,
        VK_ESCAPE => Key::Escape,
        VK_TAB => Key::Tab,
        VK_BACK => Key::Backspace,
        VK_RETURN => Key::Enter,
        VK_SPACE => Key::Space,
        VK_INSERT => Key::Insert,
        VK_DELETE => Key::Delete,
        VK_HOME => Key::Home,
        VK_END => Key::End,
        VK_PRIOR => Key::PageUp,
        VK_NEXT => Key::PageDown,
        // Letters and digits have the codes of their ASCII characters.
        _ if (0x30..=0x39).contains(&code) || (0x41..=0x5a).contains(&code) => {
            Key::from_name(char::from(code as u8).encode_utf8(&mut [0; 4]))?
        }
        _ => return None,
    })
}

/// Puts characters together that arrive as two UTF-16 units.
#[derive(Default)]
pub struct TextInput {
    first_half: Option<u16>,
}

impl TextInput {
    fn push(&mut self, unit: u16) -> Option<String> {
        if (0xd800..0xdc00).contains(&unit) {
            self.first_half = Some(unit);
            return None;
        }
        let units = self.first_half.take().into_iter().chain([unit]);
        let text: String = char::decode_utf16(units).filter_map(Result::ok).collect();
        (!text.is_empty() && !text.chars().any(char::is_control)).then_some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: i16, y: i16) -> isize {
        ((y as u16 as isize) << 16) | x as u16 as isize
    }

    /// Open, with a window from (100, 100) to (300, 300).
    fn open(keyboard: bool) -> Shared {
        let shared = Shared::new();
        shared.update(&Wants {
            open: true,
            pointer: false,
            keyboard,
            toggle_key: VK_F8.0,
            hud_key: VK_F9.0,
            area: Some(Rect::from_min_max(pos2(100.0, 100.0), pos2(300.0, 300.0))),
        });
        shared
    }

    fn send(shared: &Shared, message: u32, wparam: usize, lparam: isize) -> bool {
        shared.message(message, wparam, lparam, Modifiers::NONE)
    }

    #[test]
    fn clicks_go_to_the_window_under_the_pointer() {
        let shared = open(false);
        assert!(send(&shared, WM_LBUTTONDOWN, 0, at(150, 150)));
        assert!(send(&shared, WM_LBUTTONUP, 0, at(150, 150)));
        assert!(!send(&shared, WM_LBUTTONDOWN, 0, at(50, 150)));
        assert!(!send(&shared, WM_LBUTTONUP, 0, at(50, 150)));
        shared.update(&Wants { open: false, pointer: true, keyboard: true, toggle_key: 0, hud_key: 0, area: None });
        assert!(!send(&shared, WM_LBUTTONDOWN, 0, at(150, 150)));
    }

    #[test]
    fn releases_follow_their_press() {
        let shared = open(false);
        // Pressed in the interface, released over the game.
        assert!(send(&shared, WM_LBUTTONDOWN, 0, at(150, 150)));
        assert!(send(&shared, WM_MOUSEMOVE, 0, at(50, 50)));
        assert!(send(&shared, WM_LBUTTONUP, 0, at(50, 50)));
        // Pressed in the game, released over the interface.
        assert!(!send(&shared, WM_LBUTTONDOWN, 0, at(50, 50)));
        assert!(!send(&shared, WM_MOUSEMOVE, 0, at(150, 150)));
        assert!(!send(&shared, WM_LBUTTONUP, 0, at(150, 150)));
        assert!(send(&shared, WM_MOUSEMOVE, 0, at(150, 150)));
    }

    #[test]
    fn keys_only_go_to_the_interface_when_it_wants_them() {
        let shared = open(false);
        assert!(!send(&shared, WM_KEYDOWN, 0x41, 0));
        assert!(!send(&shared, WM_CHAR, 0x61, 0));
        let shared = open(true);
        assert!(send(&shared, WM_KEYDOWN, 0x41, 0));
        assert!(send(&shared, WM_CHAR, 0x61, 0));
        // Closing while a key is down must not leave its release to the game.
        shared.update(&Wants { open: false, pointer: false, keyboard: false, toggle_key: 0, hud_key: 0, area: None });
        shared.release_all();
        assert!(send(&shared, WM_KEYUP, 0x41, 0));
        assert!(!send(&shared, WM_KEYUP, 0x41, 0));
    }

    #[test]
    fn the_toggle_key_works_while_closed_and_does_not_repeat() {
        let shared = Shared::new();
        shared.toggle_key.store(VK_F8.0, Relaxed);
        assert!(send(&shared, WM_KEYDOWN, VK_F8.0 as usize, 0));
        assert!(shared.take_toggle());
        assert!(send(&shared, WM_KEYDOWN, VK_F8.0 as usize, 1 << 30));
        assert!(!shared.take_toggle());
        assert!(send(&shared, WM_KEYUP, VK_F8.0 as usize, 0));
        assert!(!shared.take_hud_toggle());
        shared.hud_key.store(VK_F9.0, Relaxed);
        assert!(send(&shared, WM_KEYDOWN, VK_F9.0 as usize, 0));
        assert!(shared.take_hud_toggle() && !shared.take_toggle());
    }

    #[test]
    fn events_arrive_in_points_and_in_order() {
        let shared = open(true);
        send(&shared, WM_RBUTTONDOWN, 0, at(200, 100));
        send(&shared, WM_KEYDOWN, 0x5a, 0);
        send(&shared, WM_CHAR, 0xd83d, 0);
        send(&shared, WM_CHAR, 0xdc34, 0);
        send(&shared, WM_CHAR, 0x08, 0);
        let events = shared.take_events(vec2(0.5, 0.5), &mut TextInput::default());
        assert_eq!(events[0], Event::PointerMoved(pos2(100.0, 50.0)));
        assert!(matches!(
            events[1],
            Event::PointerButton { button: PointerButton::Secondary, pressed: true, .. }
        ));
        assert!(matches!(events[2], Event::Key { key: Key::Z, pressed: true, .. }));
        assert_eq!(events[3], Event::Text("\u{1f434}".to_owned()));
        assert_eq!(events.len(), 4);
    }
}
