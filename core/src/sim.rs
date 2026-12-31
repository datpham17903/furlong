//! Decoder for the race simulation blob (`race_scenario` / `simDataBase64`).
//!
//! The Global layout is read directly from its declared sizes. When that fails
//! the Japanese layout is recovered by scanning, as the original does.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::Read;

use base64::Engine;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HorseFrame {
    pub distance: f64,
    pub lane: i32,
    /// Centimetres per second.
    pub speed: i32,
    pub hp: i32,
    pub temptation: i32,
    /// Index of the runner blocking from the front, or -1.
    pub block_front: i32,
}

#[derive(Debug, Clone, Default)]
pub struct Frame {
    pub time: f64,
    pub horses: Vec<HorseFrame>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct HorseResult {
    /// Zero-based.
    pub finish_order: i32,
    pub finish_time: f64,
    pub finish_diff_time: f64,
    pub start_delay: f64,
    pub guts_order: i32,
    pub wiz_order: i32,
    pub last_spurt_start: f64,
    pub running_style: i32,
    pub defeat: i32,
    pub finish_time_raw: f64,
}

pub mod event_type {
    pub const SKILL: i32 = 3;
    pub const COMPETE_TOP: i32 = 4;
    pub const COMPETE_FIGHT: i32 = 5;
    pub const RELEASE_CONSERVE_POWER: i32 = 6;
    pub const STAMINA_LIMIT_BREAK_BUFF: i32 = 7;
    pub const COMPETE_BEFORE_SPURT: i32 = 8;
    pub const STAMINA_KEEP: i32 = 9;
    pub const SECURE_LEAD: i32 = 10;
}

#[derive(Debug, Clone, Default)]
pub struct SimEvent {
    pub time: f64,
    pub kind: i32,
    pub params: Vec<i32>,
}

impl SimEvent {
    pub fn is_skill(&self) -> bool {
        self.kind == event_type::SKILL
    }
    /// Zero-based index of the runner the event belongs to.
    pub fn runner(&self) -> usize {
        self.params.first().map_or(usize::MAX, |&p| p as usize)
    }
    pub fn skill_id(&self) -> i32 {
        self.params.get(1).copied().unwrap_or(0)
    }
    /// Duration reported by the simulator, in 1/10000 s.
    pub fn duration_param(&self) -> Option<i32> {
        self.params.get(2).copied()
    }
    pub fn group(&self) -> Option<i32> {
        self.params.get(3).copied()
    }
}

#[derive(Debug, Clone, Default)]
pub struct RaceSim {
    pub version: i32,
    pub distance_diff_max: f64,
    pub frames: Vec<Frame>,
    pub results: Vec<HorseResult>,
    pub events: Vec<SimEvent>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SimError(pub String);

impl fmt::Display for SimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for SimError {}

type Result<T> = std::result::Result<T, SimError>;

fn out_of_bounds() -> SimError {
    SimError("Out-of-bounds race data".into())
}

/// More runners or frames than this means the header was misread.
const MAX_HORSES: i32 = 64;
const MAX_FRAMES: i32 = 100_000;

struct View<'a>(&'a [u8]);

macro_rules! reader {
    ($name:ident, $ty:ty) => {
        fn $name(&self, offset: usize) -> Result<$ty> {
            const LEN: usize = std::mem::size_of::<$ty>();
            let end = offset.checked_add(LEN).ok_or_else(out_of_bounds)?;
            let bytes = self.0.get(offset..end).ok_or_else(out_of_bounds)?;
            Ok(<$ty>::from_le_bytes(bytes.try_into().unwrap()))
        }
    };
}

impl View<'_> {
    reader!(i32, i32);
    reader!(i16, i16);
    reader!(u16, u16);
    reader!(u8, u8);
    reader!(i8, i8);
    reader!(f32_raw, f32);

    fn f32(&self, offset: usize) -> Result<f64> {
        self.f32_raw(offset).map(f64::from)
    }
    fn len(&self) -> usize {
        self.0.len()
    }
    /// A length field, which must not be negative.
    fn size(&self, offset: usize) -> Result<usize> {
        usize::try_from(self.i32(offset)?).map_err(|_| out_of_bounds())
    }
    fn count(&self, offset: usize, max: i32) -> Result<usize> {
        let count = self.i32(offset)?;
        if (0..=max).contains(&count) {
            Ok(count as usize)
        } else {
            Err(out_of_bounds())
        }
    }
}

/// Reads the version and the offset of the race struct.
fn header(view: &View) -> Result<(i32, usize)> {
    let length = view.size(0)?;
    if 4 + length > view.len() {
        return Err(out_of_bounds());
    }
    Ok((view.i32(4)?, 4 + length))
}

fn horse_frame(view: &View, offset: usize) -> Result<HorseFrame> {
    Ok(HorseFrame {
        distance: view.f32(offset)?,
        lane: view.u16(offset + 4)?.into(),
        speed: view.u16(offset + 6)?.into(),
        hp: view.u16(offset + 8)?.into(),
        temptation: view.i8(offset + 10)?.into(),
        block_front: view.i8(offset + 11)?.into(),
    })
}

fn horse_result(view: &View, offset: usize) -> Result<HorseResult> {
    Ok(HorseResult {
        finish_order: view.i32(offset)?,
        finish_time: view.f32(offset + 4)?,
        finish_diff_time: view.f32(offset + 8)?,
        start_delay: view.f32(offset + 12)?,
        guts_order: view.u8(offset + 16)?.into(),
        wiz_order: view.u8(offset + 17)?.into(),
        last_spurt_start: view.f32(offset + 18)?,
        running_style: view.u8(offset + 22)?.into(),
        defeat: view.i32(offset + 23)?,
        finish_time_raw: view.f32(offset + 27)?,
    })
}

fn params(view: &View, offset: usize, count: usize) -> Result<Vec<i32>> {
    (0..count).map(|i| view.i32(offset + i * 4)).collect()
}

fn decode_global(view: &View) -> Result<RaceSim> {
    let (version, mut at) = header(view)?;
    let distance_diff_max = view.f32(at)?;
    let horse_count = view.count(at + 4, MAX_HORSES)?;
    let horse_frame_size = view.size(at + 8)?;
    let horse_result_size = view.size(at + 12)?;
    at += 16;
    at += 4 + view.size(at)?;

    let frame_count = view.count(at, MAX_FRAMES)?;
    let frame_size = view.size(at + 4)?;
    at += 8;
    let mut frames = Vec::with_capacity(frame_count.min(4096));
    for _ in 0..frame_count {
        let horses = (0..horse_count)
            .map(|i| horse_frame(view, at + 4 + i * horse_frame_size))
            .collect::<Result<_>>()?;
        frames.push(Frame { time: view.f32(at)?, horses });
        at += frame_size;
    }
    at += 4 + view.size(at)?;

    let mut results = Vec::with_capacity(horse_count);
    for _ in 0..horse_count {
        results.push(horse_result(view, at)?);
        at += horse_result_size;
    }
    at += 4 + view.size(at)?;

    let event_count = view.count(at, MAX_FRAMES)?;
    at += 4;
    let mut events = Vec::with_capacity(event_count.min(4096));
    for _ in 0..event_count {
        let size = usize::try_from(view.i16(at)?).map_err(|_| out_of_bounds())?;
        at += 2;
        let count = view.i8(at + 5)?.max(0) as usize;
        events.push(SimEvent {
            time: view.f32(at)?,
            kind: view.i8(at + 4)?.into(),
            params: params(view, at + 6, count)?,
        });
        at += size;
    }
    Ok(RaceSim { version, distance_diff_max, frames, results, events })
}

// ---------------------------------------------------------------------------
// Japanese layout

const JP_HORSE_FRAME: usize = 12;
const JP_RESULT_CORE: usize = 39;
/// Later frame times are taken as misread. The original stops at 200 s, which
/// loses the end of the longest races.
const JP_MAX_TIME: f64 = 300.0;

fn jp_frame_size(horses: usize) -> usize {
    4 + horses * JP_HORSE_FRAME
}

fn jp_valid_frame(view: &View, offset: usize, horses: usize) -> bool {
    if offset < 32 || offset + jp_frame_size(horses) > view.len() {
        return false;
    }
    let Ok(time) = view.f32(offset) else { return false };
    if !(0.0..=JP_MAX_TIME).contains(&time) {
        return false;
    }
    (0..horses).all(|i| {
        horse_frame(view, offset + 4 + i * JP_HORSE_FRAME).is_ok_and(|h| {
            (0.0..=10000.0).contains(&h.distance)
                && h.lane <= 20000
                && h.speed <= 10000
                && h.hp <= 6000
        })
    })
}

fn jp_frame(view: &View, offset: usize, horses: usize) -> Result<Frame> {
    let horses = (0..horses)
        .map(|i| {
            let mut horse = horse_frame(view, offset + 4 + i * JP_HORSE_FRAME)?;
            horse.lane = horse.lane.min(10000);
            horse.temptation &= 0xff;
            Ok(horse)
        })
        .collect::<Result<_>>()?;
    Ok(Frame { time: view.f32(offset)?, horses })
}

fn jp_next_block(view: &View, from: usize, horses: usize, last: f64) -> Option<usize> {
    let size = jp_frame_size(horses);
    let end = view.len().checked_sub(size)?;
    let mut offset = from;
    while offset <= end {
        let start = offset;
        offset += 4;
        if !jp_valid_frame(view, start, horses) {
            continue;
        }
        let time = view.f32(start).ok()?;
        if time <= last {
            continue;
        }
        if jp_valid_frame(view, start + size, horses) {
            let next = view.f32(start + size).ok()?;
            if time < next && next <= JP_MAX_TIME {
                return Some(start);
            }
        }
        if start < from + size {
            return Some(start);
        }
    }
    None
}

fn jp_frames(view: &View, horses: usize) -> Result<Vec<Frame>> {
    let size = jp_frame_size(horses);
    let mut frames = Vec::new();
    let mut last = -1.0;
    let mut start = if jp_valid_frame(view, 32, horses) {
        Some(32)
    } else {
        jp_next_block(view, 32, horses, -1.0)
    };
    while let Some(mut at) = start {
        let before = frames.len();
        while jp_valid_frame(view, at, horses) {
            let time = view.f32(at)?;
            if time <= last {
                break;
            }
            frames.push(jp_frame(view, at, horses)?);
            last = time;
            at += size;
        }
        if frames.len() == before {
            break;
        }
        start = jp_next_block(view, at, horses, last);
    }
    frames.sort_by(|a, b| a.time.total_cmp(&b.time));
    let mut seen = HashSet::new();
    frames.retain(|f| seen.insert(crate::js_round(f.time * 1e6) as i64));
    Ok(frames)
}

fn jp_result(view: &View, offset: usize) -> Result<(HorseResult, usize)> {
    let mut result = horse_result(view, offset)?;
    let skipped = view.i32(offset + 35)?;
    if !(0..=512).contains(&skipped) {
        return Err(SimError("Invalid JP uma result payload".into()));
    }
    let next = offset + JP_RESULT_CORE + skipped as usize * 5;
    if next > view.len() {
        return Err(out_of_bounds());
    }
    if !(1..=4).contains(&result.running_style) {
        result.running_style = 0;
    }
    Ok((result, next))
}

fn jp_results_near(view: &View, guess: usize, horses: usize) -> Option<(Vec<HorseResult>, usize)> {
    let end = (guess + 128).min(view.len().saturating_sub(1));
    (guess..end).step_by(4).find_map(|start| {
        let mut at = start;
        let mut results = Vec::with_capacity(horses);
        for _ in 0..horses {
            let (result, next) = jp_result(view, at).ok()?;
            results.push(result);
            at = next;
        }
        let orders: HashSet<i32> = results.iter().map(|r| r.finish_order).collect();
        (orders.len() == horses).then_some((results, at))
    })
}

fn jp_results_anywhere(view: &View) -> Vec<HorseResult> {
    let mut by_order: HashMap<i32, usize> = HashMap::new();
    let mut results = Vec::new();
    for offset in 32..=view.len().saturating_sub(JP_RESULT_CORE) {
        if let Ok((result, _)) = jp_result(view, offset) {
            by_order.entry(result.finish_order).or_insert_with(|| {
                results.push(result);
                results.len()
            });
        }
    }
    results
}

fn jp_events(view: &View, start: usize, count: usize) -> Vec<SimEvent> {
    let mut events = Vec::new();
    let mut at = start;
    while events.len() < count {
        let event = (|| {
            let param_count = usize::from(view.u8(at + 5)?);
            let end = at + 6 + param_count * 4 + 3;
            if param_count > 64 || end > view.len() {
                return Err(out_of_bounds());
            }
            let event = SimEvent {
                time: view.f32(at)?,
                kind: view.u8(at + 4)?.into(),
                params: params(view, at + 6, param_count)?,
            };
            Ok((event, end))
        })();
        match event {
            Ok((event, end)) if (0.0..=1000.0).contains(&event.time) => {
                events.push(event);
                at = end;
            }
            _ => break,
        }
    }
    events
}

fn decode_jp(view: &View) -> Result<RaceSim> {
    let (version, at) = header(view)?;
    let distance_diff_max = view.f32(at)?;
    let horses = view.count(at + 4, MAX_HORSES)?;
    if horses == 0 {
        return Err(SimError("Failed to parse JP uma results".into()));
    }
    let frames = jp_frames(view, horses)?;
    let after_frames = 32 + frames.len() * jp_frame_size(horses);
    let near = jp_results_near(view, after_frames + 12, horses);
    let (results, end) = match near {
        Some((results, end)) => (results, Some(end)),
        None => (jp_results_anywhere(view), None),
    };
    if results.is_empty() {
        return Err(SimError("Failed to parse JP uma results".into()));
    }
    let mut events = Vec::new();
    if let Some(end) = end.filter(|end| end + 10 <= view.len()) {
        let sync_root = view.i32(end)?;
        let count = view.i32(end + 4)?;
        let sim_version = view.u16(end + 8)?;
        if (0..=1).contains(&sync_root) && (0..=5000).contains(&count) && sim_version <= 10000 {
            for padding in 0..=8 {
                let found = jp_events(view, end + 10 + padding, count as usize);
                let done = found.len() == count as usize;
                if done || found.len() > events.len() {
                    events = found;
                }
                if done {
                    break;
                }
            }
        }
    }
    Ok(RaceSim { version, distance_diff_max, frames, results, events })
}

/// Decodes the uncompressed blob.
pub fn decode(bytes: &[u8]) -> Result<RaceSim> {
    let view = View(bytes);
    decode_global(&view).or_else(|global| {
        decode_jp(&view).map_err(|jp| {
            SimError(format!(
                "Failed to parse race data. Global parser error: {global}. JP parser error: {jp}"
            ))
        })
    })
}

/// Largest uncompressed replay we accept. Real ones are well below 1 MiB.
const MAX_INFLATED: u64 = 64 << 20;

/// Decodes the base64, compressed form found in race files.
pub fn decode_base64(text: &str) -> Result<RaceSim> {
    let compact: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let packed = base64::engine::general_purpose::STANDARD
        .decode(compact)
        .map_err(|e| SimError(format!("Replay data is not valid base64: {e}")))?;
    let mut bytes = Vec::new();
    let read = if packed.starts_with(&[0x1f, 0x8b]) {
        flate2::read::GzDecoder::new(&packed[..]).take(MAX_INFLATED).read_to_end(&mut bytes)
    } else {
        flate2::read::ZlibDecoder::new(&packed[..]).take(MAX_INFLATED).read_to_end(&mut bytes)
    };
    read.map_err(|e| SimError(format!("Replay data could not be decompressed: {e}")))?;
    decode(&bytes)
}

impl RaceSim {
    /// Whether the numbers make enough sense to calculate with.
    pub fn is_consistent(&self) -> bool {
        let runners = self.results.len();
        let frames = self.frames.iter().all(|f| {
            f.horses.len() == runners
                && f.time.is_finite()
                && f.horses.iter().all(|h| h.distance.abs() < 1e5)
        });
        frames
            && self.frames.windows(2).all(|pair| pair[0].time <= pair[1].time)
            && self.events.iter().all(|e| e.time.is_finite())
            && self.results.iter().all(|r| {
                r.finish_time_raw.is_finite()
                    && r.start_delay.is_finite()
                    && r.last_spurt_start.is_finite()
                    && (0..runners as i32).contains(&r.finish_order)
            })
    }

    pub fn horse(&self, frame: usize, runner: usize) -> Option<&HorseFrame> {
        self.frames.get(frame)?.horses.get(runner)
    }

    pub fn start_hp(&self, runner: usize) -> Option<i32> {
        self.horse(0, runner).map(|h| h.hp)
    }

    pub fn end_time(&self) -> f64 {
        self.frames.last().map_or(0.0, |f| f.time)
    }

    /// Skill activations of one runner, in file order.
    pub fn skills_of(&self, runner: usize) -> impl Iterator<Item = &SimEvent> {
        self.events
            .iter()
            .filter(move |e| e.is_skill() && e.runner() == runner)
    }

    /// Course length, from where the winner was when crossing the line.
    pub fn race_distance(&self) -> f64 {
        let winner = self
            .results
            .iter()
            .enumerate()
            .filter(|(_, r)| r.finish_time_raw > 0.0)
            .min_by(|a, b| a.1.finish_time_raw.total_cmp(&b.1.finish_time_raw));
        let Some((index, result)) = winner else { return 0.0 };
        if self.frames.is_empty() || !result.finish_time_raw.is_finite() {
            return 0.0;
        }
        let frame = self
            .frames
            .partition_point(|f| f.time <= result.finish_time_raw)
            .saturating_sub(1);
        let distance = self.horse(frame, index).map_or(0.0, |h| h.distance);
        crate::js_round(distance / 100.0) * 100.0
    }

    /// Distance of a runner at any moment, interpolated between frames.
    pub fn distance_at(&self, runner: usize, time: f64) -> f64 {
        let at = |i: usize| self.horse(i, runner).map_or(0.0, |h| h.distance);
        let (Some(first), Some(last)) = (self.frames.first(), self.frames.last()) else {
            return 0.0;
        };
        if time <= first.time {
            return at(0);
        }
        if time >= last.time {
            return at(self.frames.len() - 1);
        }
        let next = self.frames.partition_point(|f| f.time < time);
        let (t1, t2) = (self.frames[next - 1].time, self.frames[next].time);
        let (d1, d2) = (at(next - 1), at(next));
        if t1 == t2 {
            return d1;
        }
        d1 + (d2 - d1) * ((time - t1) / (t2 - t1))
    }

    /// HP keeps changing after the line in the raw data; hold it at the value
    /// of the first frame after each runner finished.
    pub fn freeze_hp_at_finish(&mut self) {
        for (index, result) in self.results.iter().enumerate() {
            let finish = result.finish_time_raw;
            if !finish.is_finite() || finish <= 0.0 {
                continue;
            }
            let start = self.frames.partition_point(|f| f.time < finish);
            let Some(hp) = self
                .frames
                .get(start)
                .and_then(|f| f.horses.get(index))
                .map(|h| h.hp)
            else {
                continue;
            };
            for frame in &mut self.frames[start..] {
                if let Some(horse) = frame.horses.get_mut(index) {
                    horse.hp = hp;
                }
            }
        }
    }
}
