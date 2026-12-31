//! Touches, handed over from the thread that Android uses for views.

use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Mutex, MutexGuard};

use egui::{pos2, Event, Modifiers, PointerButton, Pos2, Rect, TouchDeviceId, TouchId, TouchPhase};

// `MotionEvent.ACTION_…`
const DOWN: i32 = 0;
const UP: i32 = 1;
const MOVE: i32 = 2;
const CANCEL: i32 = 3;
const POINTER_DOWN: i32 = 5;
const POINTER_UP: i32 = 6;

#[derive(Debug, Clone, Copy)]
struct Touch {
    action: i32,
    finger: i32,
    /// In pixels.
    x: f32,
    y: f32,
}

/// What the interface reacts to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Grab {
    Nothing,
    /// In pixels.
    Area(Rect),
    Everything,
}

pub struct Shared {
    grab: Mutex<Grab>,
    /// The fingers on the screen belong to the interface.
    ours: AtomicBool,
    queue: Mutex<Vec<Touch>>,
    tapped: AtomicBool,
    held: AtomicBool,
}

pub static SHARED: Shared = Shared::new();

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Shared {
    const fn new() -> Self {
        Self {
            grab: Mutex::new(Grab::Nothing),
            ours: AtomicBool::new(false),
            queue: Mutex::new(Vec::new()),
            tapped: AtomicBool::new(false),
            held: AtomicBool::new(false),
        }
    }

    pub fn set_grab(&self, grab: Grab) {
        *lock(&self.grab) = grab;
    }

    /// The round button, or the menu of Hachimi Edge.
    pub fn press_button(&self, held: bool) {
        if held { &self.held } else { &self.tapped }.store(true, SeqCst);
    }

    /// Whether the window should open or close.
    pub fn take_tap(&self) -> bool {
        self.tapped.swap(false, SeqCst)
    }

    /// Whether the overlay should be turned on or off.
    pub fn take_hold(&self) -> bool {
        self.held.swap(false, SeqCst)
    }

    /// Whether somebody has touched the interface since it was last asked.
    pub fn is_waiting(&self) -> bool {
        self.tapped.load(SeqCst) || self.held.load(SeqCst) || !lock(&self.queue).is_empty()
    }

    /// Handles a touch. Returns whether to keep it from the game. Whoever gets the
    /// first finger gets everything until the last one is lifted.
    pub fn touch(&self, action: i32, finger: i32, x: f32, y: f32) -> bool {
        if action == DOWN {
            let ours = match *lock(&self.grab) {
                Grab::Nothing => false,
                Grab::Area(area) => area.contains(pos2(x, y)),
                Grab::Everything => true,
            };
            self.ours.store(ours, SeqCst);
        }
        let ours = self.ours.load(SeqCst);
        if ours {
            let mut queue = lock(&self.queue);
            // Nobody may be there to take them for a moment.
            if queue.len() < 1000 || action != MOVE {
                queue.push(Touch { action, finger, x, y });
            }
        }
        ours
    }
}

/// Turns touches into what egui expects. The first finger acts as the pointer.
#[derive(Default)]
pub struct Fingers {
    pointer: Option<i32>,
}

impl Fingers {
    /// Everything since the last call. `points` is the size of a pixel in points.
    ///
    /// Stops after a finger has come down, and leaves the rest for the next frame:
    /// egui looks for what was touched at the last position of a frame, which may be
    /// somewhere else already.
    pub fn take_events(&mut self, shared: &Shared, points: f32) -> Vec<Event> {
        let touches: Vec<Touch> = {
            let mut queue = lock(&shared.queue);
            let down = queue.iter().position(|touch| touch.action == DOWN);
            let count = down.map_or(queue.len(), |at| at + 1);
            queue.drain(..count).collect()
        };
        let mut events = Vec::new();
        for Touch { action, finger, x, y } in touches {
            let pos = pos2(x * points, y * points);
            let phase = match action {
                DOWN | POINTER_DOWN => TouchPhase::Start,
                UP | POINTER_UP => TouchPhase::End,
                CANCEL => TouchPhase::Cancel,
                _ => TouchPhase::Move,
            };
            events.push(Event::Touch {
                device_id: TouchDeviceId(0),
                id: TouchId(finger as u64),
                phase,
                pos,
                force: None,
            });
            if action == DOWN {
                self.pointer = Some(finger);
            }
            if self.pointer == Some(finger) {
                self.point(phase, pos, &mut events);
            }
        }
        events
    }

    fn point(&mut self, phase: TouchPhase, pos: Pos2, events: &mut Vec<Event>) {
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        match phase {
            TouchPhase::Start => events.extend([Event::PointerMoved(pos), button(true)]),
            TouchPhase::Move => events.push(Event::PointerMoved(pos)),
            TouchPhase::End => {
                events.extend([Event::PointerMoved(pos), button(false), Event::PointerGone]);
                self.pointer = None;
            }
            TouchPhase::Cancel => {
                // Released elsewhere, so that nothing is clicked.
                events.push(Event::PointerGone);
                self.pointer = None;
            }
        }
    }
}
