//! Speed and HP of one runner over time.

use egui::text::{LayoutJob, TextWrapping};
use egui::{pos2, vec2, Align2, Color32, Id, Painter, Rect, Sense, Shape, Stroke, Ui};
use furlong_core::db::Database;
use furlong_core::race::Race;
use furlong_core::sim::{HorseFrame, SimEvent};
use furlong_core::targeting::skills_targeting;
use furlong_core::{js_round, labels, skills};

use crate::settings::GraphSettings;
use crate::theme::{self, bold, muted, regular, strong};
use crate::view::RaceView;

// Checked for contrast and color blindness against the panel color.
const SPEED: Color32 = Color32::from_rgb(0x33, 0x8C, 0xED);
const HP: Color32 = Color32::from_rgb(0xE7, 0x66, 0x24);
const SKILL: Color32 = Color32::from_rgb(0x00, 0xA8, 0x88);
const OTHER: Color32 = Color32::from_rgb(0x98, 0x87, 0xEF);
const TARGETED: Color32 = Color32::from_rgb(0xEB, 0x62, 0x63);
const RUSHED: Color32 = Color32::from_rgb(0xF5, 0xBC, 0x42);

const AXIS: f32 = 46.0;
const STRIP_ROW: f32 = 17.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Skill,
    Targeted,
    Other,
}

impl Kind {
    fn color(self) -> Color32 {
        match self {
            Kind::Skill => SKILL,
            Kind::Targeted => TARGETED,
            Kind::Other => OTHER,
        }
    }
}

struct Event {
    time: f64,
    end: f64,
    name: String,
    /// Without the trainer, for the chart.
    short: String,
    kind: Kind,
    params: String,
}

struct Stretch {
    from: f64,
    to: f64,
    name: String,
    blocked: bool,
}

struct Sample {
    time: f64,
    distance: f64,
    /// m/s
    speed: f64,
    hp: f64,
}

/// One runner's race over time.
pub struct Timeline {
    samples: Vec<Sample>,
    events: Vec<Event>,
    stretches: Vec<Stretch>,
    goal: f64,
    last_spurt: Option<f64>,
}

impl Timeline {
    pub fn new(race: &Race, names: &[String], runner: usize) -> Self {
        let sim = &race.sim;
        let distance = sim.race_distance();
        let samples: Vec<Sample> = sim
            .frames
            .iter()
            .map(|f| {
                let h = &f.horses[runner];
                Sample {
                    time: f.time,
                    distance: h.distance,
                    speed: f64::from(h.speed) / 100.0,
                    hp: f64::from(h.hp),
                }
            })
            .collect();

        let skill_name = |id| Database::global().skill_name(id);
        let mut events = Vec::new();
        for event in sim.events.iter().filter(|e| e.runner() == runner) {
            let params: Vec<String> = event.params.iter().map(i32::to_string).collect();
            let (kind, name, length) = if event.is_skill() {
                let length = effect_length(event, distance);
                (Kind::Skill, skill_name(event.skill_id()), length)
            } else if event.params.is_empty() {
                continue;
            } else {
                let name = labels::race_event(event.kind).map(str::to_owned);
                (Kind::Other, name.unwrap_or_else(|| format!("Event {}", event.kind)), 0.0)
            };
            let end = event.time + length;
            let short = name.clone();
            events.push(Event { time: event.time, end, name, short, kind, params: params.join(", ") });
        }
        for (event, state) in skills_targeting(sim, &race.horses, runner) {
            if !state.is_hit() || event.runner() == runner {
                continue;
            }
            let by = names.get(event.runner()).map_or("?", String::as_str);
            let caster = race.horse(event.runner()).map_or(by, |h| h.display_name());
            events.push(Event {
                short: format!("{} by {caster}", skill_name(event.skill_id())),
                time: event.time,
                end: event.time + effect_length(event, distance),
                name: format!("{} by {by}", skill_name(event.skill_id())),
                kind: Kind::Targeted,
                params: String::new(),
            });
        }
        events.sort_by(|a, b| a.time.total_cmp(&b.time));

        let result = &sim.results[runner];
        let last_spurt = Some(result.last_spurt_start)
            .filter(|start| *start > 0.0)
            .and_then(|start| time_at(&samples, start));
        let blocked = |h: &HorseFrame| h.block_front;
        let rushed = |h: &HorseFrame| h.temptation;
        let mut stretches: Vec<Stretch> = runs(race, runner, blocked, -1)
            .into_iter()
            .map(|(from, to, by)| {
                let by = usize::try_from(by).ok().and_then(|i| names.get(i));
                let name = format!("Blocked by {}", by.map_or("?", String::as_str));
                Stretch { from, to, name, blocked: true }
            })
            .collect();
        stretches.extend(runs(race, runner, rushed, 0).into_iter().map(|(from, to, mode)| {
            Stretch { from, to, name: labels::rushed(mode).to_owned(), blocked: false }
        }));
        Self { samples, events, stretches, goal: result.finish_time_raw, last_spurt }
    }

    fn at(&self, time: f64) -> usize {
        let next = self.samples.partition_point(|s| s.time < time);
        let before = next.saturating_sub(1);
        match (self.samples.get(before), self.samples.get(next)) {
            (Some(a), Some(b)) if (b.time - time).abs() < (a.time - time).abs() => next,
            _ => before,
        }
    }
}

/// How long a skill works; 0 for passives and instant effects.
fn effect_length(event: &SimEvent, distance: f64) -> f64 {
    if skills::base_time(event.skill_id(), event.group()) > 0 {
        skills::event_duration(event, distance)
    } else {
        0.0
    }
}

fn time_at(samples: &[Sample], distance: f64) -> Option<f64> {
    let next = samples.iter().position(|s| s.distance >= distance)?;
    let (a, b) = (&samples[next.checked_sub(1)?], &samples[next]);
    let step = b.distance - a.distance;
    let share = if step > 0.0 { (distance - a.distance) / step } else { 0.0 };
    Some(a.time + (b.time - a.time) * share)
}

/// Stretches of time in which a frame value stays the same and is not `idle`.
fn runs(
    race: &Race,
    runner: usize,
    value: impl Fn(&HorseFrame) -> i32,
    idle: i32,
) -> Vec<(f64, f64, i32)> {
    let mut out = Vec::new();
    let (mut current, mut since, mut previous) = (idle, 0.0, 0.0);
    for frame in &race.sim.frames {
        let now = value(&frame.horses[runner]);
        if now != current {
            if current != idle {
                out.push((since, previous, current));
            }
            (current, since) = (now, previous);
        }
        previous = frame.time;
    }
    if current != idle {
        out.push((since, previous, current));
    }
    out
}

pub struct State {
    pub runner: usize,
    /// Visible time as shares of the race.
    window: (f64, f64),
}

impl State {
    pub fn new(runner: usize) -> Self {
        Self { runner, window: (0.0, 1.0) }
    }
}

pub fn show(ui: &mut Ui, view: &RaceView, state: &mut State, settings: &mut GraphSettings) {
    if state.runner >= view.timelines.len() {
        state.runner = view.focus();
    }
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt("graph-runner")
            .width(230.0)
            .selected_text(view.names.get(state.runner).map_or("", String::as_str))
            .show_ui(ui, |ui| {
                for row in view.analysis.by_finish() {
                    ui.selectable_value(&mut state.runner, row.index, &view.names[row.index]);
                }
            });
        ui.checkbox(&mut settings.skills, "Skills");
        ui.checkbox(&mut settings.targeted_skills, "Targeted skills");
        ui.checkbox(&mut settings.other_events, "Other events");
        ui.checkbox(&mut settings.blocks, "Blocked");
        ui.checkbox(&mut settings.rushed, "Rushed");
    });
    let Some(timeline) = view.timelines.get(state.runner).filter(|t| t.samples.len() > 1) else {
        ui.label("This race has no replay data.");
        return;
    };
    theme::panel().show(ui, |ui| charts(ui, timeline, state, settings));
    ui.add_space(4.0);
    events_table(ui, timeline);
}

struct Pane {
    title: &'static str,
    height: f32,
    color: Color32,
    value: fn(&[Sample], usize) -> f64,
    digits: usize,
    from_zero: bool,
}

const PANES: [Pane; 4] = [
    Pane {
        title: "Speed (m/s)",
        height: 130.0,
        color: SPEED,
        value: |s, i| s[i].speed,
        digits: 0,
        from_zero: true,
    },
    Pane { title: "HP", height: 100.0, color: HP, value: |s, i| s[i].hp, digits: 0, from_zero: true },
    Pane {
        title: "Speed change per frame (m/s)",
        height: 66.0,
        color: SPEED,
        value: |s, i| if i == 0 { 0.0 } else { s[i].speed - s[i - 1].speed },
        digits: 1,
        from_zero: false,
    },
    Pane {
        title: "HP change per frame",
        height: 66.0,
        color: HP,
        value: |s, i| if i == 0 { 0.0 } else { s[i].hp - s[i - 1].hp },
        digits: 0,
        from_zero: false,
    },
];

/// A round step that gives about `count` grid lines over `range`.
fn grid_step(range: f64, count: f64) -> f64 {
    let raw = (range / count).max(1e-6);
    let power = 10f64.powf(raw.log10().floor());
    let factor = [1.0, 2.0, 5.0, 10.0].into_iter().find(|f| f * power >= raw).unwrap_or(10.0);
    factor * power
}

struct Axis {
    left: f32,
    width: f32,
    from: f64,
    to: f64,
}

impl Axis {
    fn x(&self, time: f64) -> f32 {
        self.left + ((time - self.from) / (self.to - self.from)) as f32 * self.width
    }
    fn time(&self, x: f32) -> f64 {
        self.from + f64::from((x - self.left) / self.width) * (self.to - self.from)
    }
}

fn charts(ui: &mut Ui, timeline: &Timeline, state: &mut State, settings: &GraphSettings) {
    let samples = &timeline.samples;
    let (start, end) = (samples[0].time, samples[samples.len() - 1].time);
    let length = (end - start).max(0.1);
    let axis = Axis {
        left: ui.cursor().left() + AXIS,
        width: (ui.available_width() - AXIS - 6.0).max(40.0),
        from: start + state.window.0 * length,
        to: start + state.window.1 * length,
    };
    let shown = |e: &&Event| match e.kind {
        Kind::Skill => settings.skills,
        Kind::Targeted => settings.targeted_skills,
        Kind::Other => settings.other_events,
    };
    let events: Vec<&Event> = timeline
        .events
        .iter()
        .filter(shown)
        .filter(|e| e.end >= axis.from && e.time <= axis.to)
        .collect();

    ui.spacing_mut().item_spacing.y = 6.0;
    let mut areas = Vec::new();
    for (i, pane) in PANES.iter().enumerate() {
        if i == 2 {
            event_strip(ui, &axis, &events);
        }
        ui.horizontal(|ui| {
            ui.add_space(AXIS);
            ui.label(theme::small(pane.title));
        });
        let size = vec2(ui.available_width(), pane.height);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let area = Rect::from_x_y_ranges(axis.left..=axis.left + axis.width, rect.y_range());
        stretches(ui.painter(), area, &axis, timeline, settings);
        draw_pane(ui.painter(), area, &axis, samples, pane);
        for event in &events {
            if event.time >= axis.from {
                let line = Stroke::new(1.0, theme::alpha(event.kind.color(), 0.45));
                ui.painter().vline(axis.x(event.time), area.y_range(), line);
            }
        }
        for time in [Some(timeline.goal), timeline.last_spurt].into_iter().flatten() {
            if (axis.from..=axis.to).contains(&time) {
                let x = axis.x(time);
                let line = [pos2(x, area.top()), pos2(x, area.bottom())];
                let stroke = Stroke::new(1.5, theme::MUTED);
                ui.painter().extend(Shape::dashed_line(&line, stroke, 5.0, 4.0));
            }
        }
        areas.push(area);
    }
    phase_labels(ui.painter(), &axis, timeline, areas[0]);
    time_axis(ui, &axis);
    let area = areas[0].union(areas[areas.len() - 1]);
    crosshair(ui, &axis, timeline, state, &events, area, settings);
    range_slider(ui, &axis, samples, state);
    legend(ui, settings);
}

/// Bars for skills and markers for other events, stacked so that no two overlap.
fn event_strip(ui: &mut Ui, axis: &Axis, events: &[&Event]) {
    let mut ends: Vec<f32> = Vec::new();
    let right = axis.left + axis.width;
    let placed: Vec<_> = events
        .iter()
        .map(|event| {
            let from = axis.x(event.time.max(axis.from));
            let to = axis.x(event.end.min(axis.to)).max(from + 3.0);
            // Labels go to the right of the bar if they fit there, else to the
            // left, else to the side with more room.
            let (before, after) = (from - 4.0 - axis.left, right - to - 4.0);
            let font = regular(11.0);
            let mut job = LayoutJob::simple_singleline(event.short.clone(), font, theme::TEXT);
            let width = ui.painter().layout_job(job.clone()).size().x;
            let on_left = width > after && before > after;
            let room = if on_left { before } else { after };
            job.wrap = TextWrapping::truncate_at_width(room.max(1.0));
            let galley = ui.painter().layout_job(job);
            let width = galley.size().x;
            let (left, last) =
                if on_left { (from - 4.0 - width, to) } else { (from, to + 4.0 + width) };
            let row = ends.iter().position(|end| left >= *end + 8.0).unwrap_or(ends.len());
            if row == ends.len() {
                ends.push(last);
            } else {
                ends[row] = last;
            }
            (event, from, to, galley, if on_left { left } else { to + 4.0 }, row)
        })
        .collect();
    if placed.is_empty() {
        return;
    }
    let height = ends.len() as f32 * STRIP_ROW;
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let clip = Rect::from_x_y_ranges(axis.left..=right + 6.0, rect.y_range());
    let painter = ui.painter_at(clip);
    for (event, from, to, galley, text, row) in placed {
        let y = rect.top() + (row as f32 + 0.5) * STRIP_ROW;
        let bar = Rect::from_x_y_ranges(from..=to, y - 5.0..=y + 5.0);
        painter.rect_filled(bar, 2.0, event.kind.color());
        let line = Stroke::new(1.0, theme::alpha(event.kind.color(), 0.3));
        painter.vline(from, rect.top()..=rect.bottom(), line);
        painter.galley(pos2(text, y - galley.size().y / 2.0), galley, theme::TEXT);
    }
}

fn stretches(
    painter: &Painter,
    area: Rect,
    axis: &Axis,
    timeline: &Timeline,
    settings: &GraphSettings,
) {
    for s in &timeline.stretches {
        let wanted = if s.blocked { settings.blocks } else { settings.rushed };
        if !wanted || s.to < axis.from || s.from > axis.to {
            continue;
        }
        let color = if s.blocked { TARGETED } else { RUSHED };
        let (from, to) = (axis.x(s.from.max(axis.from)), axis.x(s.to.min(axis.to)));
        let area = Rect::from_x_y_ranges(from..=to, area.y_range());
        painter.rect_filled(area, 0.0, theme::alpha(color, 0.16));
    }
}

fn draw_pane(painter: &Painter, area: Rect, axis: &Axis, samples: &[Sample], pane: &Pane) {
    let first = samples.partition_point(|s| s.time < axis.from).saturating_sub(1);
    let last = (samples.partition_point(|s| s.time <= axis.to) + 1).min(samples.len());
    let values: Vec<(f64, f64)> =
        (first..last).map(|i| (samples[i].time, (pane.value)(samples, i))).collect();
    let (mut low, mut high) =
        values.iter().fold((f64::MAX, f64::MIN), |(lo, hi), (_, v)| (lo.min(*v), hi.max(*v)));
    if pane.from_zero {
        low = low.min(0.0);
    }
    (low, high) = (low.min(0.0), high.max(0.0));
    let spare = ((high - low) * 0.06).max(0.01);
    high += spare;
    if low < 0.0 {
        low -= spare;
    }
    let y = |v: f64| area.bottom() - ((v - low) / (high - low)) as f32 * area.height();
    let step = grid_step(high - low, f64::from(area.height() / 30.0));
    let mut value = (low / step).ceil() * step;
    while value <= high {
        let strength = if value.abs() < step / 10.0 { 1.0 } else { 0.55 };
        let line = Stroke::new(1.0, theme::alpha(theme::BORDER, strength));
        painter.hline(area.x_range(), y(value), line);
        let digits = pane.digits.max(if step < 1.0 { 1 } else { 0 });
        let text = format!("{:.digits$}", if value.abs() < step / 10.0 { 0.0 } else { value });
        let at = pos2(area.left() - 6.0, y(value));
        theme::text(painter, at, Align2::RIGHT_CENTER, text, regular(11.0), theme::MUTED);
        value += step;
    }
    let points = values.iter().map(|&(time, v)| pos2(axis.x(time), y(v))).collect();
    let clipped = painter.with_clip_rect(area.expand(1.0).intersect(painter.clip_rect()));
    clipped.add(Shape::line(points, Stroke::new(2.0, pane.color)));
}

fn phase_labels(painter: &Painter, axis: &Axis, timeline: &Timeline, area: Rect) {
    for (time, name) in [(Some(timeline.goal), "Goal in"), (timeline.last_spurt, "Last spurt")] {
        let Some(time) = time.filter(|t| (axis.from..=axis.to).contains(t)) else { continue };
        let at = pos2(axis.x(time) - 4.0, area.bottom() - 10.0);
        theme::text(painter, at, Align2::RIGHT_CENTER, name, bold(11.0), theme::TEXT);
    }
}

fn time_axis(ui: &mut Ui, axis: &Axis) {
    let size = vec2(ui.available_width(), 16.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let step = grid_step(axis.to - axis.from, f64::from(axis.width / 70.0));
    let mut time = (axis.from / step).ceil() * step;
    while time <= axis.to {
        let digits = if step < 0.1 { 2 } else { usize::from(step < 1.0) };
        let at = pos2(axis.x(time), rect.center().y);
        let text = format!("{time:.digits$} s");
        theme::text(ui.painter(), at, Align2::CENTER_CENTER, text, regular(11.0), theme::MUTED);
        time += step;
    }
}

fn crosshair(
    ui: &mut Ui,
    axis: &Axis,
    timeline: &Timeline,
    state: &mut State,
    events: &[&Event],
    area: Rect,
    settings: &GraphSettings,
) {
    let response = ui.interact(area, Id::new("graph-area"), Sense::click_and_drag());
    if response.dragged() {
        let width = state.window.1 - state.window.0;
        let shift = f64::from(-response.drag_delta().x / axis.width) * width;
        let from = (state.window.0 + shift).clamp(0.0, 1.0 - width);
        state.window = (from, from + width);
    }
    if response.double_clicked() {
        state.window = (0.0, 1.0);
    }
    let Some(pointer) = response.hover_pos() else { return };
    let zoom = ui.input(|i| i.zoom_delta());
    if zoom != 1.0 {
        let share = f64::from(((pointer.x - axis.left) / axis.width).clamp(0.0, 1.0));
        let width = state.window.1 - state.window.0;
        let next = (width / f64::from(zoom)).clamp(0.02, 1.0);
        let anchor = state.window.0 + share * width;
        let from = (anchor - share * next).clamp(0.0, 1.0 - next);
        state.window = (from, from + next);
    }
    let samples = &timeline.samples;
    let index = timeline.at(axis.time(pointer.x));
    let sample = &samples[index];
    let x = axis.x(sample.time);
    ui.painter().vline(x, area.y_range(), Stroke::new(1.0, theme::TEXT));
    let previous = &samples[index.saturating_sub(1)];
    let active: Vec<&&Event> = events
        .iter()
        .filter(|e| sample.time >= e.time - 0.04 && sample.time <= e.end.max(e.time + 0.1))
        .collect();
    let around: Vec<&Stretch> = timeline
        .stretches
        .iter()
        .filter(|s| if s.blocked { settings.blocks } else { settings.rushed })
        .filter(|s| sample.time >= s.from && sample.time <= s.to)
        .collect();
    response.on_hover_ui_at_pointer(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.label(strong(format!("{:.2} s   {:.1} m", sample.time, sample.distance)));
        ui.label(format!(
            "Speed: {:.2} m/s ({:+.2})",
            sample.speed,
            sample.speed - previous.speed
        ));
        ui.label(format!("HP: {} ({:+})", js_round(sample.hp), js_round(sample.hp - previous.hp)));
        for event in active {
            dot_line(ui, event.kind.color(), &event.name);
        }
        for stretch in around {
            dot_line(ui, if stretch.blocked { TARGETED } else { RUSHED }, &stretch.name);
        }
    });
}

fn dot_line(ui: &mut Ui, color: Color32, text: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (rect, _) = ui.allocate_exact_size(vec2(9.0, 9.0), Sense::hover());
        ui.painter().rect_filled(rect, 2.0, color);
        ui.label(text);
    });
}

/// Small overview of the whole race with handles for the visible part.
fn range_slider(ui: &mut Ui, axis: &Axis, samples: &[Sample], state: &mut State) {
    let size = vec2(ui.available_width(), 26.0);
    let (row, _) = ui.allocate_exact_size(size, Sense::hover());
    let bar = Rect::from_x_y_ranges(axis.left..=axis.left + axis.width, row.y_range());
    let x = |share: f64| bar.left() + share as f32 * bar.width();
    let painter = ui.painter_at(bar.expand(6.0));
    painter.rect_filled(bar, 3.0, theme::BACKGROUND);
    let (start, end) = (samples[0].time, samples[samples.len() - 1].time);
    let fastest = samples.iter().map(|s| s.speed).fold(1.0, f64::max);
    let step = (samples.len() / 200).max(1);
    let line = samples
        .iter()
        .step_by(step)
        .map(|s| {
            let share = (s.time - start) / (end - start).max(0.1);
            pos2(x(share), bar.bottom() - 2.0 - (s.speed / fastest) as f32 * (bar.height() - 5.0))
        })
        .collect();
    painter.add(Shape::line(line, Stroke::new(1.0, theme::MUTED)));
    let (from, to) = state.window;
    let window = Rect::from_x_y_ranges(x(from)..=x(to), bar.y_range());
    painter.rect_filled(window, 3.0, theme::alpha(theme::ACCENT, 0.18));

    let share = |delta: f32| f64::from(delta / bar.width());
    let middle = ui.interact(window.shrink2(vec2(6.0, 0.0)), Id::new("graph-pan"), Sense::drag());
    if middle.dragged() {
        let width = to - from;
        let start = (from + share(middle.drag_delta().x)).clamp(0.0, 1.0 - width);
        state.window = (start, start + width);
    }
    for (is_end, at) in [(false, from), (true, to)] {
        let handle = Rect::from_center_size(pos2(x(at), bar.center().y), vec2(8.0, bar.height()));
        let id = Id::new(("graph-handle", is_end));
        let response = ui
            .interact(handle.expand2(vec2(4.0, 0.0)), id, Sense::drag())
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        let color = if response.hovered() || response.dragged() { Color32::WHITE } else { theme::ACCENT };
        painter.rect_filled(handle.shrink2(vec2(2.0, 3.0)), 2.0, color);
        if response.dragged() {
            let delta = share(response.drag_delta().x);
            if is_end {
                state.window.1 = (to + delta).clamp(from + 0.02, 1.0);
            } else {
                state.window.0 = (from + delta).clamp(0.0, to - 0.02);
            }
        }
    }
}

fn legend(ui: &mut Ui, settings: &GraphSettings) {
    ui.horizontal_wrapped(|ui| {
        ui.add_space(AXIS);
        for (wanted, color, name) in [
            (settings.skills, SKILL, "Own skill"),
            (settings.targeted_skills, TARGETED, "Skill from an opponent"),
            (settings.other_events, OTHER, "Other race event"),
            (settings.blocks, theme::alpha(TARGETED, 0.35), "Blocked"),
            (settings.rushed, theme::alpha(RUSHED, 0.35), "Rushed"),
        ] {
            if wanted {
                dot_line(ui, color, name);
            }
        }
        ui.label(theme::small("Drag to move, double-click to see the whole race."));
    });
}

fn events_table(ui: &mut Ui, timeline: &Timeline) {
    let events: Vec<&Event> = timeline.events.iter().filter(|e| e.kind == Kind::Other).collect();
    ui.collapsing(format!("Race events other than skills ({})", events.len()), |ui| {
        if events.is_empty() {
            ui.label(muted("None for this uma."));
            return;
        }
        egui::Grid::new("race-events").striped(true).num_columns(3).show(ui, |ui| {
            for title in ["Time", "Event", "Parameters"] {
                ui.label(muted(title));
            }
            ui.end_row();
            for event in events {
                ui.label(format!("{:.2} s", event.time));
                ui.label(&event.name);
                ui.label(&event.params);
                ui.end_row();
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_steps_are_round() {
        assert_eq!(grid_step(100.0, 5.0), 20.0);
        assert_eq!(grid_step(23.0, 4.0), 10.0);
        assert!((grid_step(0.9, 3.0) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn timelines_cover_the_race() {
        for (_, text) in crate::testing::golden_races() {
            for view in crate::testing::views(&text) {
                for timeline in &view.timelines {
                    assert_eq!(timeline.samples.len(), view.race.sim.frames.len());
                    assert!(timeline.events.windows(2).all(|e| e[0].time <= e[1].time));
                    assert!(timeline.stretches.iter().all(|s| s.from <= s.to));
                }
            }
        }
    }
}
