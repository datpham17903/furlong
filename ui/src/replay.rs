//! The animated replay.

use egui::{
    pos2, vec2, Align2, Color32, Context, CornerRadius, Id, Key, Painter, Pos2, Rect, Response,
    Sense, Shape, Stroke, StrokeKind, Ui,
};
use furlong_core::analysis::{Span, DUELING, FRENZIED, SPOT_STRUGGLE};
use furlong_core::gamedata::{Course, GameData};
use furlong_core::physics::position_keep_range;
use furlong_core::{heuristics, js_round, labels, physics};

use crate::course_map;
use crate::icons::{self, Icons};
use crate::moment::{self, runners_at, Runner};
use crate::settings::ReplaySettings;
use crate::theme::{self, bold, regular, strong};
use crate::view::RaceView;

const STEP_SECONDS: f64 = 1.0 / 15.0;
pub const CAMERA: std::ops::RangeInclusive<f64> = 20.0..=400.0;
const DEBUFF: Color32 = Color32::from_rgb(255, 204, 203);
const STYLE_ZONES: [(i32, &str, Color32); 3] = [
    (2, "Pace", Color32::from_rgb(190, 110, 220)),
    (3, "Late", Color32::from_rgb(96, 140, 255)),
    (4, "End", Color32::from_rgb(80, 190, 110)),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Visibility {
    #[default]
    Shown,
    Dimmed,
    Hidden,
}

impl Visibility {
    fn next(self) -> Self {
        match self {
            Self::Shown => Self::Dimmed,
            Self::Dimmed => Self::Hidden,
            Self::Hidden => Self::Shown,
        }
    }
    fn opacity(self) -> f32 {
        if self == Self::Shown { 1.0 } else { 0.3 }
    }
}

pub struct State {
    pub time: f64,
    pub playing: bool,
    rate: f64,
    visibility: Vec<Visibility>,
}

impl Default for State {
    fn default() -> Self {
        Self { time: 0.0, playing: false, rate: 1.0, visibility: Vec::new() }
    }
}

impl State {
    fn visibility(&self, runner: usize) -> Visibility {
        self.visibility.get(runner).copied().unwrap_or_default()
    }

    fn end(view: &RaceView) -> f64 {
        view.race.sim.end_time()
    }

    fn play_pause(&mut self, view: &RaceView) {
        if !self.playing && self.time >= Self::end(view) - 1e-6 {
            self.time = 0.0;
        }
        self.playing = !self.playing;
    }

    /// Moves time forward and reacts to the keyboard.
    fn advance(&mut self, ctx: &Context, view: &RaceView, keyboard: bool) {
        let end = Self::end(view);
        let dt = f64::from(ctx.input(|i| i.stable_dt)).min(0.1);
        let mut rate = if self.playing { self.rate } else { 0.0 };
        if keyboard && !ctx.egui_wants_keyboard_input() {
            let (space, up, down, left, right) = ctx.input(|i| {
                (
                    i.key_pressed(Key::Space),
                    i.key_pressed(Key::ArrowUp),
                    i.key_pressed(Key::ArrowDown),
                    i.key_down(Key::ArrowLeft),
                    i.key_down(Key::ArrowRight),
                )
            });
            if space {
                self.play_pause(view);
            }
            if up || down {
                self.playing = false;
                self.time += if up { STEP_SECONDS } else { -STEP_SECONDS };
            }
            match (left, right) {
                (true, false) => rate = -0.5,
                (false, true) => rate = 0.5,
                _ => {}
            }
        }
        if rate != 0.0 {
            self.time += dt * rate;
            ctx.request_repaint();
        }
        if self.playing && self.time >= end {
            self.playing = false;
        }
        self.time = self.time.clamp(0.0, end.max(0.0));
    }
}

pub fn show(
    ui: &mut Ui,
    view: &RaceView,
    state: &mut State,
    settings: &mut ReplaySettings,
    icons: &mut Icons,
) {
    if view.race.sim.frames.is_empty() {
        ui.label("This race has no replay data.");
        return;
    }
    state.visibility.resize(view.names.len(), Visibility::default());
    let keyboard = ui.rect_contains_pointer(ui.max_rect());
    state.advance(ui.ctx(), view, keyboard);
    controls(ui, view, state, settings);
    let highlighted = legend(ui, view, state);
    ui.add_space(2.0);
    let height = (ui.available_height() - 6.0).clamp(230.0, 620.0);
    let size = vec2(ui.available_width(), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        state.play_pause(view);
    }
    if ui.is_rect_visible(rect) {
        let runners = runners_at(&view.race, state.time);
        let scene = Scene::new(ui, view, state, settings, runners, rect);
        scene.draw(icons, highlighted);
        scene.hover(ui, &response);
    }
}

fn controls(ui: &mut Ui, view: &RaceView, state: &mut State, settings: &mut ReplaySettings) {
    ui.horizontal(|ui| {
        let label = if state.playing { "Pause" } else { "Play" };
        let play = ui.add_sized([62.0, 26.0], egui::Button::new(strong(label)));
        if play
            .on_hover_text(
                "Space: play or pause\nUp / Down: one frame\nHold Left / Right: move slowly",
            )
            .clicked()
        {
            state.play_pause(view);
        }
        egui::ComboBox::from_id_salt("replay-rate")
            .width(58.0)
            .selected_text(format!("{}x", state.rate))
            .show_ui(ui, |ui| {
                for rate in [0.25, 0.5, 1.0, 2.0, 4.0] {
                    ui.selectable_value(&mut state.rate, rate, format!("{rate}x"));
                }
            });
        ui.menu_button("Show", |ui| toggles(ui, settings));
        ui.label(theme::small("View"));
        ui.spacing_mut().slider_width = 90.0;
        ui.add(
            egui::Slider::new(&mut settings.camera, CAMERA).step_by(5.0).suffix(" m").max_decimals(0),
        )
        .on_hover_text("Metres of the course that are visible");
    });
    timeline(ui, view, state);
}

fn toggles(ui: &mut Ui, settings: &mut ReplaySettings) {
    ui.set_min_width(170.0);
    let options: [(&mut bool, &str, &str); 10] = [
        (&mut settings.skills, "Skill labels", "Popups above umas' heads for skill procs and assorted race events like dueling. Skills with no duration are shown for 2 seconds."),
        (&mut settings.skill_timers, "Skill timers", "Shows remaining time on active skills and race modes."),
        (&mut settings.blocked, "Block indicator", "Shows when an uma is blocked in front."),
        (&mut settings.slopes, "Slopes", "Visualizes uphills and downhills on the replay (not to scale)."),
        (&mut settings.speed, "Speed [m/s]", "Directly received from the server for each race frame; inter-frame values are interpolated."),
        (&mut settings.acceleration, "Acceleration [m/s²]", "Displays each uma's current acceleration."),
        (&mut settings.heuristics, "Position Keep modes", "Displays Position Keep and related race modes. They are estimated from the recorded motion."),
        (&mut settings.course_events, "Course events", "Marker lines and labels: phase boundaries, last spurt starts, corners, straights, and slopes."),
        (&mut settings.position_keep, "Position Keep zones", "Displays position keep zones for each style, and how far back front runners check for Speed Up."),
        (&mut settings.course_map, "Course map", "Shows a small overlay of the course and highlights the portion currently visible in the replay."),
    ];
    for (value, label, help) in options {
        ui.checkbox(value, label).on_hover_text(help);
    }
}

/// Scrubber with the starts of the middle and late race marked.
fn timeline(ui: &mut Ui, view: &RaceView, state: &mut State) {
    let end = State::end(view).max(0.1);
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click_and_drag());
    let clock = 116.0;
    let bar = Rect::from_min_max(
        pos2(rect.left() + 8.0, rect.center().y - 3.0),
        pos2((rect.right() - clock).max(rect.left() + 20.0), rect.center().y + 3.0),
    );
    if let Some(pointer) = response.interact_pointer_pos() {
        if pointer.x <= bar.right() + 12.0 {
            let share = ((pointer.x - bar.left()) / bar.width()).clamp(0.0, 1.0);
            state.time = f64::from(share) * end;
        }
    }
    let painter = ui.painter();
    let x = |time: f64| bar.left() + (time / end).clamp(0.0, 1.0) as f32 * bar.width();
    painter.rect_filled(bar, 3.0, theme::RAISED);
    let played = Rect::from_min_max(bar.min, pos2(x(state.time), bar.bottom()));
    painter.rect_filled(played, 3.0, theme::ACCENT);
    let distance = view.analysis.distance;
    for (share, color) in [(1.0 / 6.0, theme::PHASES[1]), (2.0 / 3.0, theme::PHASES[2])] {
        let front = |f: &furlong_core::sim::Frame| {
            f.horses.iter().map(|h| h.distance).fold(0.0, f64::max)
        };
        let reached = view.race.sim.frames.iter().find(|f| front(f) >= distance * share);
        if let Some(frame) = reached.filter(|_| distance > 0.0) {
            let range = bar.top() - 4.0..=bar.bottom() + 4.0;
            painter.vline(x(frame.time), range, Stroke::new(2.0, color));
        }
    }
    painter.circle(
        pos2(x(state.time), bar.center().y),
        7.0,
        Color32::WHITE,
        Stroke::new(2.0, theme::ACCENT),
    );
    theme::text(
        painter,
        pos2(rect.right(), rect.center().y),
        Align2::RIGHT_CENTER,
        format!("{:.2} / {end:.2} s", state.time),
        regular(12.5),
        theme::MUTED,
    );
    response.on_hover_text("The marks show when the leader starts the middle and the late race.");
}

/// Runner list. A click cycles between shown, dimmed and hidden. Returns the
/// runner under the pointer.
fn legend(ui: &mut Ui, view: &RaceView, state: &mut State) -> Option<usize> {
    let mut highlighted = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        for row in view.analysis.by_finish() {
            let Some(horse) = view.race.horse(row.index) else { continue };
            let current = state.visibility(row.index);
            let text = format!("{} {}", row.finish_order, horse.display_name());
            let ink = if current == Visibility::Shown { theme::TEXT } else { theme::MUTED };
            let galley = ui.painter().layout_no_wrap(text, regular(12.0), ink);
            let size = vec2(galley.size().x + 24.0, 20.0);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            let fill = if response.hovered() { theme::HOVER } else { theme::PANEL };
            ui.painter().rect_filled(rect, 4.0, fill);
            let dot = pos2(rect.left() + 10.0, rect.center().y);
            let color = theme::team(horse);
            match current {
                Visibility::Hidden => {
                    ui.painter().circle_stroke(dot, 4.5, Stroke::new(1.5, color));
                }
                shown => {
                    ui.painter().circle_filled(dot, 5.0, theme::alpha(color, shown.opacity()));
                }
            }
            let at = pos2(rect.left() + 19.0, rect.center().y - galley.size().y / 2.0);
            let line = galley.rect.translate(at.to_vec2());
            ui.painter().galley(at, galley, ink);
            if current == Visibility::Hidden {
                ui.painter().hline(line.x_range(), line.center().y, Stroke::new(1.0, ink));
            }
            if response.hovered() {
                highlighted = Some(row.index);
            }
            let help = format!("{}\nClick to dim, hide or show.", view.names[row.index]);
            if response.on_hover_text(help).clicked() {
                state.visibility[row.index] = current.next();
            }
        }
    });
    highlighted
}

struct Scene<'a> {
    painter: Painter,
    view: &'a RaceView,
    state: &'a State,
    settings: &'a ReplaySettings,
    runners: Vec<Runner>,
    /// Everything including the labels above the track.
    rect: Rect,
    track: Rect,
    /// Visible part of the course.
    from: f64,
    to: f64,
    icon: f32,
}

impl<'a> Scene<'a> {
    fn new(
        ui: &Ui,
        view: &'a RaceView,
        state: &'a State,
        settings: &'a ReplaySettings,
        runners: Vec<Runner>,
        rect: Rect,
    ) -> Self {
        let goal = view.analysis.distance;
        let window = settings.camera.clamp(*CAMERA.start(), *CAMERA.end());
        let leader = runners.iter().map(|r| r.distance).fold(0.0, f64::max);
        let to = (leader.min(goal) + window * 0.1).max(window);
        let icon = (rect.width() / 14.0).clamp(34.0, 64.0);
        let top = if settings.course_events { 34.0 } else { 6.0 };
        let track = Rect::from_min_max(
            rect.min + vec2(0.0, top),
            rect.max - vec2(0.0, icon * 0.5 + 4.0),
        );
        Self {
            painter: ui.painter_at(rect),
            view,
            state,
            settings,
            runners,
            rect,
            track,
            from: to - window,
            to,
            icon,
        }
    }

    fn x(&self, distance: f64) -> f32 {
        let share = (distance - self.from) / (self.to - self.from);
        self.rect.left() + share as f32 * self.rect.width()
    }

    fn y(&self, lane: f64) -> f32 {
        let share = lane / self.view.labels.max_lane;
        self.track.bottom() - share as f32 * (self.track.height() - self.icon * 0.5)
    }

    fn at(&self, runner: usize) -> Pos2 {
        let r = &self.runners[runner];
        pos2(self.x(r.distance), self.y(r.lane))
    }

    fn draw(&self, icons: &mut Icons, highlighted: Option<usize>) {
        self.painter.rect_filled(self.rect, 6.0, theme::PANEL);
        let course = GameData::global().course(self.view.analysis.course);
        if let Some(course) = course {
            self.course(course);
        }
        self.sections();
        if self.settings.position_keep {
            self.position_keep();
        }
        if self.settings.course_events {
            self.course_events(course);
        }
        if self.settings.position_keep {
            self.speed_up_checks();
        }
        // Dimmed runners go below the others.
        for wanted in [Visibility::Dimmed, Visibility::Shown] {
            for runner in 0..self.runners.len() {
                if self.state.visibility(runner) == wanted {
                    self.runner(runner, wanted, icons, highlighted == Some(runner));
                }
            }
        }
        for wanted in [Visibility::Dimmed, Visibility::Shown] {
            for runner in 0..self.runners.len() {
                if self.state.visibility(runner) == wanted {
                    self.labels(runner, wanted);
                }
            }
        }
        self.readout();
        if self.settings.course_map {
            let size = vec2((self.rect.width() * 0.26).clamp(130.0, 230.0), 0.0);
            // Opposite the leaders, so that the map does not cover them.
            let middle = (self.from + self.to) / 2.0;
            let left = if self.leader() > middle {
                self.rect.left() + 8.0
            } else {
                self.rect.right() - size.x - 8.0
            };
            let area = Rect::from_min_size(
                pos2(left, self.track.top() + 8.0),
                vec2(size.x, size.x * 0.56),
            );
            course_map::draw(&self.painter, area, self.view.analysis.course, self.from, self.to);
        }
    }

    fn band(&self, from: f64, to: f64, color: Color32) {
        let (from, to) = (from.max(self.from), to.min(self.to));
        if to > from {
            let area = Rect::from_x_y_ranges(self.x(from)..=self.x(to), self.track.y_range());
            self.painter.rect_filled(area, 0.0, color);
        }
    }

    fn course(&self, course: &Course) {
        let goal = self.view.analysis.distance;
        let last_straight = course.straights.iter().map(|s| s.start).fold(-1.0, f64::max);
        let last_corner = course.corners.iter().map(|c| c.start).fold(-1.0, f64::max);
        for s in &course.straights {
            let strength = if s.start == last_straight { 0.34 } else { 0.20 };
            let color = theme::alpha(Color32::from_rgb(79, 130, 160), strength);
            self.band(s.start, s.end.min(goal), color);
        }
        for c in &course.corners {
            let strength = if c.start == last_corner { 0.40 } else { 0.24 };
            let color = theme::alpha(Color32::from_rgb(192, 130, 80), strength);
            self.band(c.start, (c.start + c.length).min(goal), color);
        }
        if !self.settings.slopes {
            return;
        }
        for slope in &course.slopes {
            let (from, to) = (self.x(slope.start), self.x(slope.end().min(goal)));
            if slope.slope == 0.0 || to < self.rect.left() || from > self.rect.right() {
                continue;
            }
            let (ground, height) = (self.track.bottom(), self.track.height() * 0.2);
            let up = slope.slope > 0.0;
            let tip = pos2(if up { to } else { from }, ground - height);
            let color = if up {
                Color32::from_rgb(255, 170, 170)
            } else {
                Color32::from_rgb(170, 180, 255)
            };
            let (a, b) = (pos2(from, ground), pos2(to, ground));
            let corners = vec![a, b, tip];
            self.painter.add(Shape::convex_polygon(corners, theme::alpha(color, 0.18), Stroke::NONE));
            let edge = if up { [a, tip] } else { [tip, b] };
            self.painter.line_segment(edge, Stroke::new(2.0, theme::alpha(color, 0.6)));
        }
    }

    /// Ticks for the 24 sections of the course.
    fn sections(&self) {
        let goal = self.view.analysis.distance;
        let stroke = Stroke::new(1.0, theme::alpha(theme::MUTED, 0.6));
        self.painter.hline(self.rect.x_range(), self.track.bottom(), stroke);
        if goal <= 0.0 {
            return;
        }
        for section in 0..=24 {
            let distance = goal * f64::from(section) / 24.0;
            if distance < self.from || distance > self.to {
                continue;
            }
            let x = self.x(distance);
            self.painter.vline(x, self.track.bottom()..=self.track.bottom() + 6.0, stroke);
            let at = pos2(x + 3.0, self.track.bottom() + 11.0);
            let text = format!("{}m", js_round(distance));
            theme::text(&self.painter, at, Align2::LEFT_CENTER, text, regular(10.5), theme::MUTED);
        }
    }

    fn leader(&self) -> f64 {
        self.runners.iter().map(|r| r.distance).fold(0.0, f64::max)
    }

    fn position_keep(&self) {
        let goal = self.view.analysis.distance;
        let leader = self.leader();
        if leader >= goal * 10.0 / 24.0 {
            return;
        }
        for (style, name, color) in STYLE_ZONES {
            let Some((near, far)) = position_keep_range(style, goal) else { continue };
            self.band(leader - far, leader - near, theme::alpha(color, 0.32));
            let x = self.x(leader - (near + far) / 2.0);
            let at = pos2(x, self.track.top() + 9.0);
            theme::text(&self.painter, at, Align2::CENTER_CENTER, name, bold(11.0), theme::TEXT);
        }
    }

    /// How far behind them front runners look for someone to run away from.
    fn speed_up_ranges(&self) -> Vec<(usize, f64)> {
        let (goal, race) = (self.view.analysis.distance, &self.view.race);
        if goal <= 0.0 || self.state.time <= 0.0 {
            return Vec::new();
        }
        let info: Vec<(usize, &Runner, i32, bool)> = race
            .horses
            .iter()
            .filter_map(|h| {
                let runaway = self.view.analysis.row(h.index).is_some_and(|r| r.runaway);
                Some((h.index, self.runners.get(h.index)?, h.strategy(), runaway))
            })
            .collect();
        let leader = info.iter().max_by(|a, b| a.1.distance.total_cmp(&b.1.distance));
        let leader = leader.map(|i| i.0);
        let fronts = info.iter().filter(|(_, _, style, runaway)| *style == 1 && !runaway).count();
        info.iter()
            .filter(|(index, r, style, runaway)| {
                r.distance < goal * 10.0 / 24.0
                    && (matches!(r.rushed, 3 | 4)
                        || (*style == 1 || *runaway) && r.rushed == 0 && Some(*index) == leader)
            })
            .map(|&(index, _, _, runaway)| {
                (index, if runaway { 17.5 } else if fronts == 1 { 12.5 } else { 4.5 })
            })
            .collect()
    }

    fn speed_up_checks(&self) {
        for (runner, range) in self.speed_up_ranges() {
            let visibility = self.state.visibility(runner);
            let Some(horse) = self.view.race.horse(runner) else { continue };
            if visibility == Visibility::Hidden {
                continue;
            }
            let color = theme::mix(theme::team(horse), Color32::WHITE, 0.45);
            let stroke = Stroke::new(2.0, theme::alpha(color, visibility.opacity()));
            let (at, rear) = (self.at(runner), self.x(self.runners[runner].distance - range));
            let line = [pos2(rear, self.track.top()), pos2(rear, self.track.bottom())];
            self.painter.extend(Shape::dashed_line(&line, stroke, 3.0, 5.0));
            self.painter.line_segment([pos2(rear, at.y), at], stroke);
        }
    }

    fn course_events(&self, course: Option<&Course>) {
        let goal = self.view.analysis.distance;
        if goal <= 0.0 {
            return;
        }
        let quiet = theme::alpha(theme::MUTED, 0.8);
        let mut events = vec![
            (goal, "Goal in".to_owned(), theme::TEXT),
            (goal * 10.0 / 24.0, "Position Keep ends".to_owned(), quiet),
            (goal * 4.0 / 24.0, "Middle race".to_owned(), theme::PHASES[1]),
            (goal * 2.0 / 3.0, "Late race".to_owned(), theme::PHASES[2]),
        ];
        for (runner, result) in self.view.race.sim.results.iter().enumerate() {
            if result.last_spurt_start > 0.0 && self.state.visibility(runner) == Visibility::Shown {
                let name = self.view.race.horse(runner).map_or("?", |h| h.display_name());
                events.push((result.last_spurt_start, format!("Last spurt: {name}"), quiet));
            }
        }
        if let Some(course) = course {
            for (i, s) in course.straights.iter().enumerate() {
                events.push((s.start, format!("Straight {}", i + 1), quiet));
            }
            for (i, c) in course.corners.iter().enumerate() {
                let number = labels::corner_number(i, course.corners.len());
                events.push((c.start, format!("Corner {number}"), quiet));
            }
            for s in course.slopes.iter().filter(|s| s.slope != 0.0) {
                let name = if s.slope > 0.0 { "Uphill" } else { "Downhill" };
                let text = format!("{name} {:.2}%", (s.slope / 10000.0).abs());
                events.push((s.start, text, quiet));
            }
        }
        // Several runners often start their spurt at the same spot.
        events.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f64, String, Color32, usize)> = Vec::new();
        for (at, name, color) in events {
            if at < self.from || at > self.to {
                continue;
            }
            match merged.last_mut() {
                Some(last)
                    if (last.0 - at).abs() < 0.05
                        && last.1.starts_with("Last spurt")
                        && name.starts_with("Last spurt") =>
                {
                    last.3 += 1;
                }
                _ => merged.push((at, name, color, 0)),
            }
        }
        let mut ends = [self.rect.left(); 3];
        for (distance, name, color, more) in merged {
            let x = self.x(distance);
            let text = if more > 0 { format!("{name} +{more}") } else { name };
            let galley = self.painter.layout_no_wrap(text, regular(10.5), theme::TEXT);
            let row = ends.iter().position(|end| x >= *end);
            let line = Stroke::new(1.0, color);
            let points = [pos2(x, self.track.top()), pos2(x, self.track.bottom())];
            self.painter.extend(Shape::dashed_line(&points, line, 5.0, 4.0));
            // Without room for the label the line alone has to do.
            let Some(row) = row else { continue };
            ends[row] = x + galley.size().x + 10.0;
            let top = self.rect.top() + 2.0 + row as f32 * 13.0;
            let stem = theme::alpha(color, 0.5);
            self.painter.vline(x, top + 2.0..=self.track.top(), Stroke::new(1.0, stem));
            self.painter.galley(pos2(x + 3.0, top), galley, theme::TEXT);
        }
    }

    fn runner(&self, runner: usize, shown: Visibility, icons: &mut Icons, highlighted: bool) {
        let Some(horse) = self.view.race.horse(runner) else { return };
        let at = self.at(runner);
        let half = self.icon / 2.0;
        if at.x < self.rect.left() - self.icon || at.x > self.rect.right() + self.icon {
            return;
        }
        let opacity = if highlighted { 1.0 } else { shown.opacity() };
        let tint = theme::alpha(Color32::WHITE, opacity);
        let disc = at + vec2(0.0, self.icon * 0.05);
        let team = theme::alpha(theme::team(horse), opacity);
        self.painter.circle_filled(disc, self.icon * 0.41, team);
        let area = Rect::from_center_size(at, vec2(self.icon, self.icon));
        if let Some(face) = icons::face(horse.card_id, horse.chara_id) {
            icons.paint(&self.painter, &face, area, tint);
        } else {
            let number = (runner + 1).to_string();
            theme::text(&self.painter, disc, Align2::CENTER_CENTER, number, bold(15.0), tint);
        }
        let r = &self.runners[runner];
        if self.settings.blocked && r.blocked_by != -1 {
            let size = self.icon * 0.375;
            let corner = Rect::from_min_size(at + vec2(half - size, half - size), vec2(size, size));
            icons.paint(&self.painter, "blocked", corner, tint);
        }
        let mut bottom = at.y + half - 4.0;
        for (wanted, text) in [
            (self.settings.speed, format!("{:.2}", r.speed)),
            (self.settings.acceleration, format!("{:+.2}", r.acceleration)),
        ] {
            if wanted {
                let size = vec2(42.0, 17.0);
                let min = pos2(at.x - half - 6.0, bottom - size.y);
                let area = Rect::from_min_size(min, size);
                self.tag(area, &text, Color32::from_white_alpha(225), opacity);
                bottom -= size.y + 1.0;
            }
        }
        if highlighted {
            let ring = Stroke::new(2.5, Color32::WHITE);
            self.painter.circle_stroke(disc, half + 2.0, ring);
        }
    }

    fn tag(&self, area: Rect, text: &str, fill: Color32, opacity: f32) {
        let fill = theme::alpha(fill, opacity);
        let edge = Stroke::new(1.0, theme::alpha(Color32::BLACK, opacity));
        self.painter.rect(area, CornerRadius::same(4), fill, edge, StrokeKind::Middle);
        let ink = theme::alpha(Color32::BLACK, opacity);
        theme::text(&self.painter, area.center(), Align2::CENTER_CENTER, text, regular(11.5), ink);
    }

    /// What is written above a runner's head, from the bottom up.
    fn label_texts(&self, runner: usize) -> Vec<(String, bool)> {
        let time = self.state.time;
        let timers = self.settings.skill_timers;
        let analysis = &self.view.analysis;
        let mut out: Vec<(String, bool)> = Vec::new();
        let no_spans: &[Span] = &[];
        let spans = |all: &'a [Vec<Span>]| all.get(runner).map_or(no_spans, Vec::as_slice);
        let race_spans = spans(&analysis.race_spans);

        if self.settings.skills {
            let mode = self.runners[runner].rushed;
            let frenzied = race_spans.iter().any(|s| s.name == FRENZIED && s.contains(time));
            if mode != 0 {
                out.push((labels::rushed(mode).to_owned(), false));
            } else if frenzied {
                out.push(("Rushed".to_owned(), false));
            }
            // The same skill cast by several opponents becomes one label.
            let mut merged: Vec<(&str, bool, usize, f64)> = Vec::new();
            for label in self.view.labels.skills[runner].iter().filter(|l| l.visible(time)) {
                let left = (label.time + label.duration - time).max(0.0);
                let known = merged.iter_mut().find(|m| m.0 == label.name && m.1 == label.debuff);
                match known {
                    Some(known) => {
                        known.2 += 1;
                        known.3 = known.3.max(left);
                    }
                    None => merged.push((&label.name, label.debuff, 1, left)),
                }
            }
            for (name, debuff, count, left) in merged {
                let arrow = if debuff { "⬇ " } else { "" };
                let times = if count > 1 { format!(" x{count}") } else { String::new() };
                let timer = if timers && left > 0.0 { format!(" {left:.1}s") } else { String::new() };
                out.push((format!("{arrow}{name}{times}{timer}"), debuff));
            }
        }
        let mut states: Vec<&Span> = Vec::new();
        if self.settings.skills {
            states.extend(race_spans.iter().filter(|s| s.name != FRENZIED));
            states.extend(spans(&analysis.warning_spans));
        }
        if self.settings.heuristics {
            states.extend(spans(&analysis.mode_spans));
        }
        states.retain(|s| s.contains(time));
        states.sort_by(|a, b| a.time.total_cmp(&b.time).then_with(|| a.name.cmp(&b.name)));
        const TIMED: [&str; 7] = [
            DUELING,
            SPOT_STRUGGLE,
            heuristics::PACE_UP,
            heuristics::PACE_DOWN,
            heuristics::SPEED_UP,
            heuristics::OVERTAKE,
            heuristics::DOWNHILL,
        ];
        for span in states {
            let timed = TIMED.contains(&&*span.name) || span.name.starts_with("Rushed (");
            let text = if timers && timed {
                format!("{} {:.1}s", span.name, span.end() - time)
            } else {
                span.name.to_string()
            };
            if !out.iter().any(|(other, _)| *other == text) {
                out.push((text, false));
            }
        }
        out
    }

    fn labels(&self, runner: usize, shown: Visibility) {
        if !self.settings.skills && !self.settings.heuristics {
            return;
        }
        let Some(horse) = self.view.race.horse(runner) else { return };
        let at = self.at(runner);
        if at.x < self.rect.left() - 40.0 || at.x > self.rect.right() + 40.0 {
            return;
        }
        let own = theme::mix(theme::team(horse), Color32::WHITE, 0.85);
        let mut y = at.y - self.icon * 0.37 - 10.0;
        for (text, debuff) in self.label_texts(runner) {
            let galley = self.painter.layout_no_wrap(text.clone(), regular(11.5), Color32::BLACK);
            let size = vec2(galley.size().x + 12.0, 17.0);
            // Runners at the edge keep their labels readable.
            let half = size.x / 2.0;
            let x = if size.x < self.rect.width() {
                at.x.clamp(self.rect.left() + half + 2.0, self.rect.right() - half - 2.0)
            } else {
                at.x
            };
            let fill = if debuff { DEBUFF } else { own };
            let area = Rect::from_center_size(pos2(x, y), size);
            self.tag(area, &text, fill, shown.opacity());
            y -= 19.0;
        }
    }

    fn readout(&self) {
        let text = format!("{} m", js_round(self.to.min(self.view.analysis.distance)));
        let at = self.rect.right_bottom() - vec2(8.0, 6.0);
        let galley = self.painter.layout_no_wrap(text, bold(13.0), theme::TEXT);
        let area = Align2::RIGHT_BOTTOM.anchor_size(at, galley.size() + vec2(14.0, 6.0));
        self.painter.rect_filled(area, 4.0, theme::BACKGROUND);
        self.painter.galley(area.min + vec2(7.0, 3.0), galley, theme::TEXT);
    }

    fn hover(&self, ui: &Ui, response: &Response) {
        let Some(pointer) = response.hover_pos() else { return };
        let reach = self.icon * 0.5;
        let nearest = (0..self.runners.len())
            .filter(|&i| self.state.visibility(i) != Visibility::Hidden)
            .map(|i| (i, self.at(i).distance(pointer)))
            .filter(|(_, distance)| *distance <= reach)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let Some((runner, _)) = nearest else { return };
        let ring = Stroke::new(2.5, Color32::WHITE);
        self.painter.circle_stroke(self.at(runner) + vec2(0.0, self.icon * 0.05), reach + 2.0, ring);
        egui::Tooltip::always_open(
            ui.ctx().clone(),
            ui.layer_id(),
            Id::new("replay-runner"),
            egui::PopupAnchor::Pointer,
        )
        .gap(14.0)
        .show(|ui| self.details(ui, runner));
    }

    fn details(&self, ui: &mut Ui, runner: usize) {
        let (view, r) = (self.view, &self.runners[runner]);
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.label(strong(&view.names[runner]));
        ui.label(format!("Distance: {:.1} m   Lane: {}", r.distance, js_round(r.lane)));
        ui.label(format!("Speed: {:.2} m/s   Accel: {:+.2} m/s²", r.speed, r.acceleration));
        if let Some(target) = moment::target_speed(self.view, runner, &self.runners[runner], self.state.time) {
            ui.label(if (target.max - target.min).abs() < 1e-9 {
                format!("Target: {:.2} m/s", target.min)
            } else {
                format!("Target: {:.2} - {:.2} m/s", target.min, target.max)
            });
        }
        if let Some((section, (speed, percent))) = self.section_roll(runner) {
            ui.label(format!(
                "Section {section} speed wit roll: {speed:+.3} m/s ({percent:+.3}%)"
            ));
        }
        let start = view.race.sim.start_hp(runner).map_or(0.0, f64::from);
        if start > 0.0 {
            let percent = r.hp / start * 100.0;
            ui.label(format!("HP: {}/{start} ({percent:.1}%)", js_round(r.hp)));
        }
        if let Some(name) = usize::try_from(r.blocked_by).ok().and_then(|i| view.names.get(i)) {
            ui.label(format!("Front blocked by: {name}"));
        }
        if self.settings.position_keep {
            if let Some((_, range)) = self.speed_up_ranges().iter().find(|(i, _)| *i == runner) {
                ui.label(format!("Speed Up rear check range: {range} m"));
            }
        }
        let delay = view.race.sim.results[runner].start_delay;
        if delay > 0.0 {
            ui.label(format!("Start delay: {:.0} ms", delay * 1000.0));
        }
    }

    fn section_roll(&self, runner: usize) -> Option<(usize, (f64, f64))> {
        let analysis = &self.view.analysis;
        let horse = self.view.race.horse(runner)?;
        let goal = analysis.distance;
        if goal <= 0.0 {
            return None;
        }
        let section = ((self.runners[runner].distance / (goal / 24.0)).max(0.0) as usize).min(23);
        let roll = *analysis.lottery.as_ref()?.sections.get(runner)?.get(section)?;
        let runaway = analysis.row(runner).is_some_and(|row| row.runaway);
        let wisdom_bonus = analysis.passives.get(runner).map_or(0.0, |p| p.wisdom);
        let roll = physics::section_wit_roll(
            goal,
            horse.stats.wisdom,
            horse.strategy_aptitude(runaway),
            horse.mood,
            wisdom_bonus,
            roll,
        );
        Some((section + 1, roll))
    }
}
