//! The overlay on top of a race while the game shows it.
//!
//! The whole race is known before it starts. The overlay follows the clock of
//! the game and only shows what has happened up to that moment.

use std::time::{Duration, Instant};

use egui::{
    vec2, Align2, Color32, Context, CornerRadius, Id, Order, Painter, Pos2, Rect, Sense,
    Shape, Stroke, StrokeKind, Vec2,
};
use furlong_core::analysis::{Span, DUELING, FRENZIED, SPOT_STRUGGLE};
use furlong_core::db::Database;
use furlong_core::gamedata::{Course, GameData};
use furlong_core::json::thousands;
use furlong_core::{heuristics, js_round, labels, skills, tracks};

use crate::icons::{self, Icons};
use crate::moment::{runners_at, target_speed, Runner, SkillLabel};
use crate::settings::{HudSettings, Panel};
use crate::theme::{self, bold, regular};
use crate::view::RaceView;

/// How long skills stay in the list of the latest ones.
const FEED_SECONDS: f64 = 6.0;
const FEED_LINES: usize = 7;
/// Cards for the player's own umas.
const MAX_CARDS: usize = 3;
const CARD_SKILLS: usize = 2;
/// Changes of speed below this are not marked.
const STEADY: f64 = 0.25;
/// Distance of the panels to the edge of the screen.
const MARGIN: f32 = 8.0;

/// The state of the race that the game is showing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clock {
    /// Seconds since the start, as in the replay data.
    pub time: f64,
    /// Whether the umas are running, if the game says so.
    pub racing: Option<bool>,
}

#[derive(Default)]
pub struct Hud {
    view: Option<RaceView>,
    clock: Option<Clock>,
    /// When the clock last moved.
    moved: Option<Instant>,
    /// When the game was last seen in the race itself.
    raced: Option<Instant>,
    /// The panels are being moved around.
    pub arranging: bool,
}

/// One race at one moment.
struct Scene<'a> {
    view: &'a RaceView,
    time: f64,
    runners: Vec<Runner>,
    /// Runners from first to last.
    order: Vec<usize>,
    goal: f64,
}

/// Where and how a panel is drawn.
struct Canvas<'a> {
    painter: &'a Painter,
    icons: &'a mut Icons,
    settings: &'a HudSettings,
    /// Size of one unit in points.
    unit: f32,
    origin: Pos2,
    opacity: f32,
}

impl Hud {
    /// A race is about to start. It follows with [`Self::set_view`].
    pub fn expect(&mut self) {
        *self = Self { arranging: self.arranging, ..Self::default() };
    }

    pub fn set_view(&mut self, view: RaceView) {
        self.view = Some(view);
    }

    /// Call it once per frame.
    pub fn set_clock(&mut self, clock: Option<Clock>, now: Instant) {
        let before = self.clock.map(|c| c.time);
        if clock.is_some_and(|c| before.is_some_and(|b| b != c.time)) {
            self.moved = Some(now);
        }
        if clock.is_some_and(|c| c.racing == Some(true)) {
            self.raced = Some(now);
        }
        self.clock = clock;
    }

    /// Whether there is a race to follow right now.
    pub fn is_live(&self, now: Instant) -> bool {
        let (Some(_), Some(clock)) = (&self.view, self.clock) else { return false };
        let recent = |at: Option<Instant>, seconds| {
            at.is_some_and(|at| now.duration_since(at) < Duration::from_secs(seconds))
        };
        match (clock.racing, self.raced) {
            // The clock stands still while a skill has its own scene.
            (Some(true), _) => true,
            // Past the finish.
            (Some(false), Some(raced)) => now.duration_since(raced) < Duration::from_secs(2),
            // The number for "racing" may change with an update of the game. A
            // running clock is as good.
            (_, _) => clock.time > 0.0 && recent(self.moved, 2),
        }
    }

    /// Draws the panels. `sample` is a race to show while arranging them.
    pub fn show(
        &mut self,
        ctx: &Context,
        settings: &mut HudSettings,
        icons: &mut Icons,
        sample: Option<&RaceView>,
    ) {
        let live = settings.enabled && self.is_live(Instant::now());
        let shown = ctx.animate_bool_with_time(Id::new("hud"), live || self.arranging, 0.25);
        if shown <= 0.0 {
            return;
        }
        let scene = match (&self.view, self.clock) {
            (Some(view), Some(clock)) if live || !self.arranging => {
                Some(Scene::new(view, clock.time))
            }
            _ => sample.map(|view| {
                // Any lively moment will do.
                let end = view.race.sim.end_time();
                let pass = ctx.input(|i| i.time) % (end * 0.6).max(1.0);
                Scene::new(view, end * 0.25 + pass)
            }),
        };
        if live || self.arranging {
            ctx.request_repaint();
        }
        for panel in Panel::ALL {
            if *settings.shown(panel) {
                self.panel(ctx, settings, icons, panel, scene.as_ref(), shown);
            }
        }
        if self.arranging {
            self.arrange_bar(ctx, settings);
        }
    }

    fn panel(
        &self,
        ctx: &Context,
        settings: &mut HudSettings,
        icons: &mut Icons,
        panel: Panel,
        scene: Option<&Scene>,
        shown: f32,
    ) {
        let screen = ctx.content_rect();
        let usual = usual_size(panel, settings);
        let size = scene.map_or(usual, |scene| scene.size(panel, settings));
        // An empty list of skills is not worth a box.
        if size.y <= 0.0 && !self.arranging {
            return;
        }
        let size = if size.y <= 0.0 { usual } else { size };
        // Many umas on a small screen get smaller rows.
        let space = screen.size() - Vec2::splat(2.0 * MARGIN);
        let unit = settings.size.min((space / size).min_elem()).max(0.1);
        let size = size * unit;
        let room = (space - size).max(Vec2::ZERO);
        let wide = screen.width() > screen.height();
        let share = *settings.position_mut(panel, wide);
        let at = screen.min + Vec2::splat(MARGIN) + room * vec2(share[0], share[1]);
        let area = egui::Area::new(Id::new(("hud", panel)))
            .fixed_pos(at)
            .constrain(false)
            .order(if self.arranging { Order::Middle } else { Order::Background })
            .interactable(self.arranging);
        area.show(ctx, |ui| {
            let sense = if self.arranging { Sense::drag() } else { Sense::empty() };
            let (rect, response) = ui.allocate_exact_size(size, sense);
            // Skills of the runners stick out to the right.
            let painter = ui.painter().with_clip_rect(screen);
            let fill = theme::alpha(theme::BACKGROUND, settings.opacity * shown);
            painter.rect_filled(rect, 7.0 * unit, fill);
            let mut canvas = Canvas {
                painter: &painter,
                icons,
                settings,
                unit,
                origin: rect.min,
                opacity: shown,
            };
            if let Some(scene) = scene {
                scene.draw(panel, &mut canvas);
            }
            if self.arranging {
                let color = if response.hovered() || response.dragged() {
                    theme::ACCENT
                } else {
                    theme::MUTED
                };
                let edge = Stroke::new(1.5, color);
                painter.rect_stroke(rect, 7.0 * unit, edge, StrokeKind::Outside);
                let tag = painter.layout_no_wrap(panel.name().into(), bold(12.0), theme::TEXT);
                let size = tag.size() + vec2(12.0, 6.0);
                // Above the panel if there is room.
                let above = (rect.top() - size.y - 2.0).max(screen.top());
                let area = Rect::from_min_size(egui::pos2(rect.left(), above), size);
                painter.rect_filled(area, 5.0, theme::SELECTED);
                painter.galley(area.min + vec2(6.0, 3.0), tag, theme::TEXT);
                let moved = response.drag_delta();
                if moved != Vec2::ZERO {
                    let next = |old: f32, moved: f32, room: f32| {
                        if room < 1.0 { old } else { (old + moved / room).clamp(0.0, 1.0) }
                    };
                    *settings.position_mut(panel, wide) =
                        [next(share[0], moved.x, room.x), next(share[1], moved.y, room.y)];
                }
                response.on_hover_cursor(egui::CursorIcon::Grab);
            }
        });
    }

    fn arrange_bar(&mut self, ctx: &Context, settings: &mut HudSettings) {
        let area = egui::Area::new(Id::new("hud-arrange"))
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .order(Order::Foreground);
        area.show(ctx, |ui| {
            theme::panel().show(ui, |ui| {
                ui.set_max_width(320.0);
                ui.vertical_centered(|ui| {
                    ui.label(theme::strong("Drag the panels to where you want them"));
                    ui.label(theme::small(
                        "Upright and sideways windows have their own positions.",
                    ));
                    ui.add_space(4.0);
                    // Two buttons in the middle of the line.
                    ui.horizontal(|ui| {
                        ui.add_space(((ui.available_width() - 210.0) / 2.0).max(0.0));
                        if ui.add_sized([130.0, 26.0], egui::Button::new("Reset positions")).clicked()
                        {
                            settings.reset_positions();
                        }
                        if ui
                            .add_sized([72.0, 26.0], egui::Button::new(theme::strong("Done")))
                            .clicked()
                        {
                            self.arranging = false;
                        }
                    });
                });
            });
        });
    }
}

/// `1st`, `2nd`, …
fn ordinal(place: usize) -> String {
    let ending = match (place % 100, place % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{place}{ending}")
}

/// `1:23.4`
fn clock(seconds: f64, digits: usize) -> String {
    let full = labels::time(seconds);
    let (whole, rest) = full.split_once('.').unwrap_or((&full, ""));
    format!("{whole}.{}", rest.get(..digits).unwrap_or(rest))
}

fn hp_color(share: f64) -> Color32 {
    if share > 0.4 {
        theme::GOOD
    } else if share > 0.15 {
        theme::WARNING
    } else {
        theme::BAD
    }
}

impl<'a> Scene<'a> {
    fn new(view: &'a RaceView, time: f64) -> Self {
        let runners = runners_at(&view.race, time);
        let mut scene =
            Self { view, time, order: Vec::new(), goal: view.analysis.distance, runners };
        // The number of umas who are described may be lower.
        let mut order: Vec<usize> =
            (0..scene.runners.len()).filter(|&i| view.race.horse(i).is_some()).collect();
        let key = |i: usize| match scene.finished(i) {
            true => (0, f64::from(view.race.sim.results[i].finish_order)),
            false => (1, -scene.runners[i].distance),
        };
        order.sort_by(|&a, &b| {
            let (a, b) = (key(a), key(b));
            a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
        });
        scene.order = order;
        scene
    }

    fn finished(&self, runner: usize) -> bool {
        let result = self.view.race.sim.results.get(runner);
        result.is_some_and(|r| r.finish_time_raw > 0.0 && self.time >= r.finish_time_raw)
    }

    fn is_own(&self, runner: usize) -> bool {
        self.view.race.own.contains(&runner)
    }

    fn name(&self, runner: usize) -> &str {
        self.view.race.horse(runner).map_or("?", |h| h.display_name())
    }

    fn hp_share(&self, runner: usize) -> f64 {
        let start = self.view.race.sim.start_hp(runner).map_or(0.0, f64::from);
        if start > 0.0 { (self.runners[runner].hp / start).clamp(0.0, 1.0) } else { 0.0 }
    }

    /// The player's umas, or the leader if there are none.
    fn focus(&self) -> Vec<usize> {
        let mut own: Vec<usize> =
            self.view.race.own.iter().copied().filter(|i| self.order.contains(i)).collect();
        own.truncate(MAX_CARDS);
        if own.is_empty() {
            own.extend(self.order.first());
        }
        own
    }

    /// Skills that affect a runner now. The same one from several opponents is
    /// only listed once, with the longest time that is left.
    fn active(&self, runner: usize) -> Vec<(&'a SkillLabel, f64)> {
        let mut out: Vec<(&SkillLabel, f64)> = Vec::new();
        let all = self.view.labels.skills.get(runner).map_or(&[][..], Vec::as_slice);
        for label in all.iter().filter(|l| l.visible(self.time)) {
            let left = (label.time + label.duration - self.time).max(0.0);
            match out.iter_mut().find(|(l, _)| l.id == label.id) {
                Some(known) => known.1 = known.1.max(left),
                None => out.push((label, left)),
            }
        }
        // The latest first.
        out.reverse();
        out
    }

    /// The most important thing that a runner is doing, in one or two words.
    fn status(&self, runner: usize) -> (String, Color32) {
        let r = &self.runners[runner];
        let analysis = &self.view.analysis;
        let running = |all: &'a [Vec<Span>], name: Option<&str>| {
            let spans = all.get(runner).map_or(&[][..], Vec::as_slice);
            spans.iter().rev().find(|s| s.contains(self.time) && name.is_none_or(|n| s.name == n))
        };
        if self.finished(runner) {
            let result = &self.view.race.sim.results[runner];
            return (clock(result.finish_time_raw, 2), theme::TEXT);
        }
        if r.hp <= 0.0 && self.time > 1.0 {
            return ("Out of HP".into(), theme::BAD);
        }
        if r.rushed != 0 || running(&analysis.race_spans, Some(FRENZIED)).is_some() {
            return ("Rushed".into(), theme::BAD);
        }
        for name in [DUELING, SPOT_STRUGGLE] {
            if running(&analysis.race_spans, Some(name)).is_some() {
                return (name.into(), theme::WARNING);
            }
        }
        if usize::try_from(r.blocked_by).is_ok() {
            return ("Blocked".into(), theme::BAD);
        }
        let spurt = self.view.race.sim.results[runner].last_spurt_start;
        if spurt > 0.0 && r.distance >= spurt {
            return ("Last spurt".into(), theme::GOLD);
        }
        if let Some(mode) = running(&analysis.mode_spans, None) {
            let color = match &*mode.name {
                heuristics::PACE_DOWN => theme::MUTED,
                heuristics::DOWNHILL => theme::GOOD,
                _ => theme::ACCENT,
            };
            return (mode.name.to_string(), color);
        }
        let style = self.view.race.horse(runner).map_or(0, |h| h.running_style);
        (labels::running_style(style).into(), theme::alpha(theme::MUTED, 0.75))
    }

    /// In units.
    fn size(&self, panel: Panel, settings: &HudSettings) -> Vec2 {
        match panel {
            Panel::Runners => vec2(Columns::new(settings).width, self.order.len() as f32 * ROW + 8.0),
            Panel::Course => COURSE,
            Panel::Own => vec2(CARD.x, self.focus().len() as f32 * CARD.y + 2.0),
            Panel::Skills => match self.feed().len() {
                0 => Vec2::ZERO,
                lines => vec2(FEED_WIDTH, lines as f32 * FEED_ROW + 8.0),
            },
        }
    }

    fn draw(&self, panel: Panel, canvas: &mut Canvas) {
        match panel {
            Panel::Runners => self.runners(canvas),
            Panel::Course => self.course(canvas),
            Panel::Own => {
                for (i, runner) in self.focus().into_iter().enumerate() {
                    self.card(canvas, runner, i as f32 * CARD.y);
                }
            }
            Panel::Skills => self.skills(canvas),
        }
    }

    fn runners(&self, canvas: &mut Canvas) {
        let columns = Columns::new(canvas.settings);
        let lead = self.order.iter().map(|&i| self.runners[i].distance).fold(0.0, f64::max);
        for (place, &runner) in self.order.iter().enumerate() {
            // Overtaking is easier to follow when the rows move.
            let id = Id::new(("hud-row", runner));
            let row = canvas.painter.ctx().animate_value_with_time(id, place as f32, 0.3);
            let top = 4.0 + row * ROW;
            let middle = top + ROW / 2.0;
            let r = &self.runners[runner];
            let finished = self.finished(runner);
            if self.is_own(runner) {
                let area = canvas.rect(3.0, top, columns.width - 6.0, ROW);
                let fill = canvas.ink(theme::alpha(theme::GOLD, 0.16));
                canvas.painter.rect_filled(area, 4.0 * canvas.unit, fill);
                let strip = canvas.rect(3.0, top + 3.0, 2.5, ROW - 6.0);
                canvas.painter.rect_filled(strip, 1.0, canvas.ink(theme::GOLD));
            }
            let number = (place + 1).to_string();
            let color = theme::finish(place as i32 + 1);
            canvas.text(18.0, middle, Align2::CENTER_CENTER, &number, bold(14.0), color);
            canvas.face(self.view, runner, 43.0, middle, 24.0);
            let ink = if self.is_own(runner) { theme::GOLD } else { theme::TEXT };
            canvas.clipped(NAME, top + 9.5, self.name(runner), bold(12.0), ink, NAME_WIDTH);
            let (status, color) = self.status(runner);
            canvas.clipped(NAME, top + 21.5, &status, regular(10.0), color, NAME_WIDTH);

            if let Some(x) = columns.hp {
                let share = self.hp_share(runner);
                canvas.bar(x, middle + 5.0, 46.0, 4.0, share, hp_color(share));
                let text = format!("{:.0}%", share * 100.0);
                canvas.text(x + 23.0, middle - 5.0, Align2::CENTER_CENTER, &text, regular(11.0), theme::TEXT);
            }
            if let Some(x) = columns.speed.filter(|_| !finished) {
                let text = format!("{:.1}", r.speed);
                canvas.text(x + 28.0, middle, Align2::RIGHT_CENTER, &text, bold(12.5), theme::TEXT);
                canvas.trend(x + 36.0, middle, r.acceleration);
            }
            if let Some(x) = columns.gap.filter(|_| !finished) {
                let behind = lead - r.distance;
                let (text, color) = if place == 0 {
                    ("Lead".to_owned(), theme::GOLD)
                } else {
                    (format!("+{behind:.1}m"), theme::MUTED)
                };
                canvas.text(x + 46.0, middle, Align2::RIGHT_CENTER, &text, regular(11.5), color);
            }
            if columns.skills {
                let mut x = columns.width + 14.0;
                for (skill, _) in self.active(runner).into_iter().take(4) {
                    canvas.skill(skill, x, middle, 21.0);
                    x += 24.0;
                }
            }
        }
    }

    /// Race phase at a distance: name and color.
    fn phase(&self, distance: f64) -> (&'static str, Color32) {
        let share = if self.goal > 0.0 { distance / self.goal } else { 0.0 };
        match share {
            s if s >= 1.0 => ("Goal", theme::GOLD),
            s if s >= 5.0 / 6.0 => ("Last spurt", theme::PHASES[3]),
            s if s >= 2.0 / 3.0 => ("Late race", theme::PHASES[2]),
            s if s >= 1.0 / 6.0 => ("Middle race", theme::PHASES[1]),
            _ => ("Early race", theme::PHASES[0]),
        }
    }

    fn course(&self, canvas: &mut Canvas) {
        let width = COURSE.x;
        let (left, right) = (12.0, width - 12.0);
        let lead = self.order.iter().map(|&i| self.runners[i].distance).fold(0.0, f64::max);
        let (phase, color) = self.phase(lead);
        canvas.text(left, 13.0, Align2::LEFT_CENTER, phase, bold(13.0), color);
        if lead < self.goal {
            let rest = format!("{} m to go", thousands(js_round(self.goal - lead)));
            canvas.text(width / 2.0, 13.0, Align2::CENTER_CENTER, &rest, bold(13.0), theme::TEXT);
        }
        let clock = clock(self.time.max(0.0), 1);
        canvas.text(right, 13.0, Align2::RIGHT_CENTER, &clock, regular(12.5), theme::MUTED);

        let course = GameData::global().course(self.view.analysis.course);
        let goal = self.goal.max(1.0);
        let x = |distance: f64| left + (distance / goal).clamp(0.0, 1.0) as f32 * (right - left);
        let (top, height) = (38.0, 8.0);
        let base = canvas.rect(left, top, right - left, height);
        canvas.painter.rect_filled(base, 2.0, canvas.ink(theme::RAISED));
        if let Some(course) = course {
            self.course_parts(canvas, course, &x, top, height);
        }
        for share in [1.0 / 6.0, 2.0 / 3.0, 5.0 / 6.0] {
            let mark = canvas.rect(x(goal * share) - 0.75, top - 2.0, 1.5, height + 4.0);
            canvas.painter.rect_filled(mark, 0.0, canvas.ink(theme::TEXT));
        }
        // The leaders go on top, and the player's umas above everybody.
        for own in [false, true] {
            for &runner in self.order.iter().rev().filter(|&&r| self.is_own(r) == own) {
                let at = x(self.runners[runner].distance);
                if own {
                    canvas.face(self.view, runner, at, top + height / 2.0 - 1.0, 20.0);
                } else if let Some(horse) = self.view.race.horse(runner) {
                    let center = canvas.at(at, top + height / 2.0);
                    let edge = Stroke::new(1.0, canvas.ink(Color32::BLACK));
                    let fill = canvas.ink(theme::mix(theme::team(horse), Color32::WHITE, 0.25));
                    canvas.painter.circle(center, 4.0 * canvas.unit, fill, edge);
                }
            }
        }
        let place = self.focus().first().map_or(lead, |&i| self.runners[i].distance);
        let mut parts = Vec::new();
        if let Some(course) = course {
            parts.push(tracks::course_name(course));
            parts.extend(section(course, place));
        }
        let last = self.order.iter().map(|&i| self.runners[i].distance).fold(f64::MAX, f64::min);
        if lead > last && lead < self.goal {
            parts.push(format!("Field {:.0} m", lead - last));
        }
        let text = parts.join("  ·  ");
        canvas.clipped(left, 62.0, &text, regular(11.0), theme::MUTED, right - left);
    }

    fn course_parts(
        &self,
        canvas: &Canvas,
        course: &Course,
        x: &dyn Fn(f64) -> f32,
        top: f32,
        height: f32,
    ) {
        let part = |from: f64, to: f64, color: Color32| {
            let area = canvas.rect(x(from), top, x(to) - x(from), height);
            canvas.painter.rect_filled(area, 0.0, canvas.ink(color));
        };
        for s in &course.straights {
            part(s.start, s.end, Color32::from_rgb(70, 112, 138));
        }
        for c in &course.corners {
            part(c.start, c.start + c.length, Color32::from_rgb(164, 111, 68));
        }
        for slope in course.slopes.iter().filter(|s| s.slope != 0.0) {
            let up = slope.slope > 0.0;
            let (from, to) = (x(slope.start), x(slope.end()));
            let color = if up { theme::BAD } else { theme::ACCENT };
            let tip = canvas.at(if up { to } else { from }, top - 9.0);
            let corners = vec![canvas.at(from, top - 2.0), canvas.at(to, top - 2.0), tip];
            let fill = canvas.ink(theme::alpha(color, 0.7));
            canvas.painter.add(Shape::convex_polygon(corners, fill, Stroke::NONE));
        }
    }

    fn card(&self, canvas: &mut Canvas, runner: usize, top: f32) {
        let r = &self.runners[runner];
        let finished = self.finished(runner);
        let place = self.order.iter().position(|&i| i == runner).map_or(0, |i| i + 1);
        let right = CARD.x - 10.0;
        canvas.face(self.view, runner, 24.0, top + 21.0, 32.0);
        let color = theme::finish(place as i32);
        let place = canvas.text(46.0, top + 13.0, Align2::LEFT_CENTER, &ordinal(place), bold(14.0), color);
        let name = place / canvas.unit + 52.0;
        let space = right - name - 58.0;
        canvas.clipped(name, top + 13.0, self.name(runner), bold(12.5), theme::TEXT, space);
        let (status, color) = self.status(runner);
        canvas.clipped(46.0, top + 29.0, &status, regular(11.0), color, 96.0);
        if !finished {
            let speed = format!("{:.2}", r.speed);
            canvas.text(right - 9.0, top + 13.0, Align2::RIGHT_CENTER, &speed, bold(14.0), theme::TEXT);
            canvas.trend(right - 3.0, top + 13.0, r.acceleration);
            if let Some(target) = target_speed(self.view, runner, r, self.time) {
                let text = format!("Target {:.2} m/s", target.max);
                canvas.text(right, top + 29.0, Align2::RIGHT_CENTER, &text, regular(10.5), theme::MUTED);
            }
        }
        let share = self.hp_share(runner);
        let y = top + 46.0;
        canvas.text(10.0, y, Align2::LEFT_CENTER, "HP", bold(11.0), theme::MUTED);
        canvas.bar(31.0, y, 136.0, 7.0, share, hp_color(share));
        let start = self.view.race.sim.start_hp(runner).unwrap_or(0);
        let hp = format!("{} / {}", thousands(js_round(r.hp.max(0.0))), thousands(f64::from(start)));
        canvas.text(right, y, Align2::RIGHT_CENTER, &hp, regular(11.0), theme::TEXT);

        let mut y = top + 62.0;
        let active = self.active(runner);
        for (skill, left) in active.into_iter().take(CARD_SKILLS) {
            canvas.skill(skill, 18.0, y, 16.0);
            let ink = if skill.debuff { theme::BAD } else { theme::TEXT };
            canvas.clipped(30.0, y, &skill.name, regular(11.5), ink, right - 30.0 - 74.0);
            if left > 0.0 {
                let share = left / skill.duration.max(0.1);
                canvas.bar(right - 68.0, y, 36.0, 4.0, share, theme::ACCENT);
                let text = format!("{left:.1}s");
                canvas.text(right, y, Align2::RIGHT_CENTER, &text, regular(10.5), theme::MUTED);
            }
            y += 18.0;
        }
    }

    /// The latest skills: when, by whom and which.
    fn feed(&self) -> Vec<(usize, &'a SkillLabel)> {
        let mut out: Vec<(usize, &SkillLabel)> = Vec::new();
        for (runner, all) in self.view.labels.skills.iter().enumerate() {
            // Opponents who are hit do not count as another activation.
            let recent = |l: &&SkillLabel| {
                !l.debuff && self.time >= l.time && self.time < l.time + FEED_SECONDS
            };
            out.extend(all.iter().filter(recent).map(|l| (runner, l)));
        }
        out.sort_by(|a, b| b.1.time.total_cmp(&a.1.time).then(a.0.cmp(&b.0)));
        out.truncate(FEED_LINES);
        out
    }

    fn skills(&self, canvas: &mut Canvas) {
        for (line, (runner, skill)) in self.feed().into_iter().enumerate() {
            let y = 4.0 + (line as f32 + 0.5) * FEED_ROW;
            let age = self.time - skill.time;
            let fade = ((FEED_SECONDS - age) / 0.8).clamp(0.0, 1.0) as f32;
            let opacity = std::mem::replace(&mut canvas.opacity, 0.0);
            canvas.opacity = opacity * fade;
            canvas.face(self.view, runner, 17.0, y, 20.0);
            canvas.skill(skill, 41.0, y, 18.0);
            let ink = if self.is_own(runner) {
                theme::GOLD
            } else if skills::is_debuff(skill.id, None) {
                theme::BAD
            } else {
                theme::TEXT
            };
            canvas.clipped(55.0, y, &skill.name, regular(12.0), ink, FEED_WIDTH - 55.0 - 8.0);
            canvas.opacity = opacity;
        }
    }
}

/// Where on the course a runner is: "Corner 3", "Uphill 1.5%".
fn section(course: &Course, distance: f64) -> Vec<String> {
    let mut out = Vec::new();
    let corner =
        course.corners.iter().position(|c| (c.start..c.start + c.length).contains(&distance));
    if let Some(i) = corner {
        out.push(format!("Corner {}", labels::corner_number(i, course.corners.len())));
    } else if course.straights.iter().any(|s| (s.start..s.end).contains(&distance)) {
        let last = course.straights.iter().map(|s| s.start).fold(0.0, f64::max);
        out.push(if distance >= last { "Final straight" } else { "Straight" }.to_owned());
    }
    if let Some(slope) = course.slopes.iter().find(|s| s.slope != 0.0 && s.contains(distance)) {
        let name = if slope.slope > 0.0 { "Uphill" } else { "Downhill" };
        out.push(format!("{name} {:.1}%", (slope.slope / 10000.0).abs()));
    }
    out
}

/// Size of a panel in an ordinary race, in units. For arranging them without one.
fn usual_size(panel: Panel, settings: &HudSettings) -> Vec2 {
    match panel {
        Panel::Runners => vec2(Columns::new(settings).width, 12.0 * ROW + 8.0),
        Panel::Course => COURSE,
        Panel::Own => vec2(CARD.x, CARD.y + 2.0),
        Panel::Skills => vec2(FEED_WIDTH, 5.0 * FEED_ROW + 8.0),
    }
}

const COURSE: Vec2 = Vec2::new(440.0, 74.0);
const ROW: f32 = 29.0;
const NAME: f32 = 60.0;
const NAME_WIDTH: f32 = 104.0;
const CARD: Vec2 = Vec2::new(268.0, 92.0);
const FEED_WIDTH: f32 = 232.0;
const FEED_ROW: f32 = 24.0;

/// Left edges of the optional columns.
struct Columns {
    hp: Option<f32>,
    speed: Option<f32>,
    gap: Option<f32>,
    skills: bool,
    width: f32,
}

impl Columns {
    fn new(settings: &HudSettings) -> Self {
        let mut x = NAME + NAME_WIDTH + 6.0;
        let mut column = |wanted: bool, width: f32| {
            wanted.then(|| {
                x += width;
                x - width
            })
        };
        let hp = column(settings.hp, 54.0);
        let speed = column(settings.speed, 46.0);
        let gap = column(settings.gap, 54.0);
        Self { hp, speed, gap, skills: settings.skills, width: x }
    }
}

/// Everything here is measured in units from the corner of the panel.
impl Canvas<'_> {
    fn at(&self, x: f32, y: f32) -> Pos2 {
        self.origin + vec2(x, y) * self.unit
    }

    fn rect(&self, x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect::from_min_size(self.at(x, y), vec2(width, height) * self.unit)
    }

    fn ink(&self, color: Color32) -> Color32 {
        theme::alpha(color, self.opacity)
    }

    fn font(&self, font: egui::FontId) -> egui::FontId {
        egui::FontId::new(font.size * self.unit, font.family)
    }

    /// Returns the width in points.
    fn text(
        &self,
        x: f32,
        y: f32,
        align: Align2,
        text: &str,
        font: egui::FontId,
        color: Color32,
    ) -> f32 {
        let (at, font) = (self.at(x, y), self.font(font));
        theme::text(self.painter, at, align, text, font, self.ink(color)).width()
    }

    /// Starts at `x`, is centred on `y` and shortened to `width`.
    fn clipped(&self, x: f32, y: f32, text: &str, font: egui::FontId, color: Color32, width: f32) {
        let (at, font) = (self.at(x, y), self.font(font));
        let (align, width) = (Align2::LEFT_CENTER, width * self.unit);
        theme::clipped_text(self.painter, at, align, text, font, self.ink(color), width);
    }

    /// Centred on `y`.
    fn bar(&self, x: f32, y: f32, width: f32, height: f32, share: f64, color: Color32) {
        let radius = CornerRadius::same((height * self.unit / 2.0).min(4.0) as u8);
        let back = self.rect(x, y - height / 2.0, width, height);
        self.painter.rect_filled(back, radius, self.ink(theme::HOVER));
        let full = width * share.clamp(0.0, 1.0) as f32;
        if full > 0.0 {
            let front = self.rect(x, y - height / 2.0, full, height);
            self.painter.rect_filled(front, radius, self.ink(color));
        }
    }

    /// An arrow for speeding up or slowing down.
    fn trend(&self, x: f32, y: f32, acceleration: f64) {
        if acceleration.abs() < STEADY {
            return;
        }
        let (tip, color) = if acceleration > 0.0 { (-4.0, theme::GOOD) } else { (4.0, theme::BAD) };
        let corners = vec![
            self.at(x, y + tip),
            self.at(x + 3.5, y - tip * 0.7),
            self.at(x - 3.5, y - tip * 0.7),
        ];
        self.painter.add(Shape::convex_polygon(corners, self.ink(color), Stroke::NONE));
    }

    fn face(&mut self, view: &RaceView, runner: usize, x: f32, y: f32, size: f32) {
        let Some(horse) = view.race.horse(runner) else { return };
        let center = self.at(x, y);
        let disc = center + vec2(0.0, size * 0.05 * self.unit);
        self.painter.circle_filled(disc, size * 0.45 * self.unit, self.ink(theme::team(horse)));
        let tint = self.ink(Color32::WHITE);
        if let Some(face) = icons::face(horse.card_id, horse.chara_id) {
            let area = Rect::from_center_size(center, Vec2::splat(size * self.unit));
            self.icons.paint(self.painter, &face, area, tint);
        } else {
            let number = (runner + 1).to_string();
            self.text(x, y, Align2::CENTER_CENTER, &number, bold(size * 0.5), Color32::WHITE);
        }
    }

    fn skill(&mut self, skill: &SkillLabel, x: f32, y: f32, size: f32) {
        let icon = Database::global().skills.get(&skill.id).map_or(0, |s| s.icon_id);
        let area = Rect::from_center_size(self.at(x, y), Vec2::splat(size * self.unit));
        let tint = self.ink(Color32::WHITE);
        self.icons.paint(self.painter, &icons::skill(icon), area, tint);
        if skill.debuff {
            let edge = Stroke::new(1.5 * self.unit, self.ink(theme::BAD));
            self.painter.rect_stroke(area, 3.0 * self.unit, edge, StrokeKind::Outside);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn views() -> Vec<RaceView> {
        let races = crate::testing::golden_races();
        races.iter().flat_map(|(_, text)| crate::testing::views(text)).collect()
    }

    #[test]
    fn places_are_written_out() {
        let all = [1, 2, 3, 4, 11, 12, 13, 21, 22].map(ordinal);
        assert_eq!(all, ["1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "21st", "22nd"]);
    }

    #[test]
    fn the_order_ends_with_the_result() {
        for view in views() {
            let start = Scene::new(&view, 5.0);
            for pair in start.order.windows(2) {
                assert!(start.runners[pair[0]].distance >= start.runners[pair[1]].distance);
            }
            let last = view.race.sim.results.iter().map(|r| r.finish_time_raw).fold(0.0, f64::max);
            let end = Scene::new(&view, last + 0.01);
            let result: Vec<usize> = view.analysis.by_finish().iter().map(|r| r.index).collect();
            assert_eq!(end.order, result);
        }
    }

    #[test]
    fn nothing_from_the_future_is_shown() {
        for view in views() {
            for time in [0.0, 12.5, 40.0, 63.0] {
                let scene = Scene::new(&view, time);
                assert!(scene.feed().iter().all(|(_, l)| l.time <= time));
                for &runner in &scene.order {
                    assert!(scene.active(runner).iter().all(|(l, _)| l.time <= time));
                    let finished = view.race.sim.results[runner].finish_time_raw <= time;
                    let (status, _) = scene.status(runner);
                    assert_eq!(status.contains(':'), finished, "{status}");
                }
            }
        }
    }

    #[test]
    fn it_follows_the_race_in_the_game() {
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        let clock = |time, racing| Some(Clock { time, racing });
        let mut hud = Hud::default();
        hud.set_clock(clock(0.0, Some(true)), start);
        assert!(!hud.is_live(start), "the race is still being analysed");
        hud.set_view(views().remove(0));
        hud.set_clock(clock(0.0, Some(false)), start);
        hud.raced = None;
        assert!(!hud.is_live(start), "the umas enter the gates");
        hud.set_clock(clock(0.1, Some(true)), after(100));
        assert!(hud.is_live(after(100)));
        // A skill has its own scene, which stops the clock.
        hud.set_clock(clock(0.1, Some(true)), after(9000));
        assert!(hud.is_live(after(9000)));
        hud.set_clock(clock(80.0, Some(false)), after(9100));
        assert!(hud.is_live(after(9100)));
        hud.set_clock(clock(80.1, Some(false)), after(12_000));
        assert!(!hud.is_live(after(12_000)));
        hud.set_clock(None, after(12_100));
        assert!(!hud.is_live(after(12_100)));

        // The state of the race is unknown.
        hud.expect();
        assert!(hud.view.is_none());
        hud.set_view(views().remove(0));
        hud.set_clock(clock(1.0, None), after(20_000));
        assert!(!hud.is_live(after(20_000)));
        hud.set_clock(clock(1.1, None), after(20_016));
        assert!(hud.is_live(after(20_016)));
        hud.set_clock(clock(1.1, None), after(23_000));
        assert!(!hud.is_live(after(23_000)));
    }
}
