//! Everything the interface shows about a race, computed once per race.

use std::collections::HashMap;

use crate::analysis::{Context, HpOutcome, ObservedSpurt, Span, SpurtInput, DUELING, FRENZIED, SPOT_STRUGGLE};
use crate::db::Database;
use crate::heuristics::{self, mode_spans, Options};
use crate::labels;
use crate::lottery::{self, Lottery};
use crate::physics::{self, adjust_stat, Stats, MODE_TIME_SCALE};
use crate::race::{Horse, Race};
use crate::skills::{self, Scaling};
use crate::targeting::targeting;
use crate::tracks::{self, CourseSource};

const RESTRAINT: i32 = 202_161;
/// Icons used for states that are not skills.
const ICON_GOOD: i32 = 20011;
const ICON_BAD: i32 = 20014;

/// HP lost to a skill.
#[derive(Debug, Clone, PartialEq)]
pub struct HpHit {
    pub skill: i32,
    pub caster: usize,
    pub time: f64,
    /// Share of max HP.
    pub ratio: f64,
    pub hp: f64,
    pub self_cost: bool,
    pub late_race: bool,
}

/// A skill activation or race state on the course.
#[derive(Debug, Clone, PartialEq)]
pub struct Activation {
    /// `None` for states such as dueling.
    pub skill: Option<i32>,
    pub name: String,
    /// `None` for modes, which only have a total duration.
    pub time: Option<f64>,
    pub duration: f64,
    /// Stretches of the course, as `(start, end)` in metres.
    pub segments: Vec<(f64, f64)>,
    pub instant: bool,
    pub icon: i32,
}

impl Activation {
    pub fn is_mode(&self) -> bool {
        self.time.is_none()
    }
    pub fn start(&self) -> f64 {
        self.segments.first().map_or(0.0, |s| s.0)
    }
    pub fn end(&self) -> f64 {
        self.segments.last().map_or(0.0, |s| s.1)
    }
}

/// Running position over a stretch of the course.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position {
    pub start: f64,
    pub end: f64,
    pub rank: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Row {
    pub index: usize,
    /// One-based.
    pub finish_order: i32,
    pub runaway: bool,
    /// Lost the first frame of acceleration.
    pub late_start: bool,
    /// Theoretical speed of a full last spurt.
    pub spurt_target: f64,
    pub spurt_target_truncated: f64,
    pub observed: ObservedSpurt,
    pub hp_at_late_start: Option<f64>,
    pub required_hp: Option<f64>,
    pub hp_hits: Vec<HpHit>,
    pub rushed: Vec<Span>,
    pub rushed_duration: f64,
    /// Restraint kept this runner from getting rushed.
    pub restraint_worked: bool,
    /// Skill id → `(target, HP)` for drains that hurt the target's last spurt.
    pub spurt_impacts: HashMap<i32, Vec<(usize, f64)>>,
    pub dueling_time: f64,
    pub downhill_time: f64,
    pub downhill_before_late: f64,
    pub downhill_late: f64,
    pub pace_up_time: f64,
    pub pace_down_time: f64,
    pub hp_outcome: Option<HpOutcome>,
    pub gap_to_previous: Option<f64>,
    pub lane_loss: Option<f64>,
    pub skill_points: i32,
    pub activations: Vec<Activation>,
    pub activation_counts: HashMap<i32, usize>,
    pub positions: Vec<Position>,
}

impl Row {
    /// Spurt speed as the game would show it: floored to two decimals.
    pub fn shown_speed(speed: f64) -> f64 {
        ((speed + 1e-9) * 100.0).floor() / 100.0
    }

    /// Observed minus theoretical spurt speed; 0 when either is unknown.
    pub fn speed_difference(&self) -> f64 {
        let target = Self::shown_speed(self.spurt_target);
        if self.observed.speed != 0.0 && target != 0.0 {
            self.observed.speed - target
        } else {
            0.0
        }
    }

    pub fn spare_hp(&self) -> Option<f64> {
        Some(self.hp_at_late_start? - self.required_hp?)
    }

    /// A duel may be hiding that the runner spurted below full speed.
    pub fn may_hide_reduced_spurt(&self) -> bool {
        self.spare_hp().is_some_and(|hp| hp < 10.0) && self.speed_difference() >= 0.05
    }

    /// Recoveries that fired after the spurt had been planned with too little HP.
    pub fn late_recoveries(&self, late_start: f64) -> Vec<&Activation> {
        if !self.spare_hp().is_some_and(|hp| hp < 0.0) {
            return Vec::new();
        }
        let late = self.activations.iter().filter(|a| !a.is_mode() && a.start() >= late_start);
        late.filter(|a| a.skill.is_some_and(skills::recovers_hp)).collect()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Analysis {
    pub course: Option<i32>,
    pub distance: f64,
    /// In runner order, only for runners the file describes.
    pub rows: Vec<Row>,
    pub lottery: Option<Lottery>,
    /// Flat stat bonuses per runner from passives and, in career, the race.
    pub passives: Vec<Stats>,
    pub team_stats: Vec<Option<Stats>>,
    /// Dueling, spot struggle and rush debuffs per runner.
    pub race_spans: Vec<Vec<Span>>,
    /// Position-keep and downhill modes per runner, for the replay.
    pub mode_spans: Vec<Vec<Span>>,
    /// Out of HP and delayed spurt markers per runner.
    pub warning_spans: Vec<Vec<Span>>,
    pub lane_loss: Option<Vec<Vec<f64>>>,
}

impl Analysis {
    pub fn row(&self, index: usize) -> Option<&Row> {
        self.rows.iter().find(|r| r.index == index)
    }

    pub fn by_finish(&self) -> Vec<&Row> {
        let mut rows: Vec<&Row> = self.rows.iter().collect();
        rows.sort_by_key(|r| r.finish_order);
        rows
    }
}

fn team_stats(race: &Race, count: usize) -> Vec<Option<Stats>> {
    let mut totals: HashMap<i64, Stats> = HashMap::new();
    let team = |h: &Horse| h.team_id.filter(|&t| t > 0);
    for horse in &race.horses {
        if let Some(team) = team(horse) {
            let adjust = |stat| adjust_stat(stat, horse.mood, 0.0);
            totals.entry(team).or_default().add(Stats {
                speed: adjust(horse.stats.speed),
                stamina: adjust(horse.stats.stamina),
                power: adjust(horse.stats.power),
                guts: adjust(horse.stats.guts),
                wisdom: adjust(horse.stats.wisdom),
            });
        }
    }
    (0..count).map(|i| team(race.horse(i)?).map(|team| totals[&team])).collect()
}

fn positions(ctx: &Context, runner: usize) -> Vec<Position> {
    let mut out = Vec::new();
    let mut current: Option<(usize, f64)> = None;
    for frame in &ctx.sim.frames {
        let distance = frame.horses[runner].distance;
        let rank = 1 + frame.horses.iter().filter(|h| h.distance > distance).count();
        match current {
            Some((old, _)) if old == rank => {}
            _ => {
                if let Some((rank, start)) = current.filter(|c| distance > c.1) {
                    out.push(Position { start, end: distance, rank });
                }
                current = Some((rank, distance));
            }
        }
    }
    if let Some((rank, start)) = current {
        out.push(Position { start, end: ctx.distance, rank });
    }
    out
}

/// Time spans in which the replay marks the runner as rushed.
fn rushed_spans(ctx: &Context, runner: usize, race_spans: &[Span]) -> Vec<Span> {
    let mut out = Vec::new();
    let (mut mode, mut start, mut previous) = (0, 0.0, 0.0);
    let mut close = |mode: i32, start: f64, end: f64| {
        if mode != 0 && end > start {
            out.push(Span::new(start, end - start, labels::rushed(mode)));
        }
    };
    for frame in &ctx.sim.frames {
        let now = frame.horses[runner].temptation;
        if now != mode {
            close(mode, start, previous);
            (mode, start) = (now, previous);
        }
        previous = frame.time;
    }
    close(mode, start, previous);
    out.extend(race_spans.iter().filter(|s| s.name == FRENZIED).cloned());
    out
}

/// Rushing lasts 3, 6, 9 or 12 s; frames only show it approximately.
fn rushed_duration(spans: &[Span]) -> f64 {
    let Some(start) = spans.iter().map(|s| s.time).reduce(f64::min) else { return 0.0 };
    let frenzied = spans.iter().filter(|s| s.name.contains("Frenzied")).map(|s| s.time);
    if let Some(frenzied) = frenzied.reduce(f64::min) {
        return (frenzied - start).max(0.0) + 5.0;
    }
    let mut intervals: Vec<(f64, f64)> = spans.iter().map(|s| (s.time, s.end())).collect();
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut total, mut covered) = (0.0, f64::NEG_INFINITY);
    for (from, to) in intervals {
        total += (to - from.max(covered)).max(0.0);
        covered = covered.max(to);
    }
    [3.0, 6.0, 9.0, 12.0]
        .into_iter()
        .min_by(|a: &f64, b| (a - total).abs().total_cmp(&(b - total).abs()))
        .unwrap_or(0.0)
}

struct Totals {
    time: f64,
    segments: Vec<(f64, f64)>,
}

fn mode_total(ctx: &Context, runner: usize, modes: &[Span], names: &[&str]) -> Totals {
    let matching: Vec<&Span> = modes.iter().filter(|s| names.contains(&&*s.name)).collect();
    let at = |time| ctx.sim.distance_at(runner, time);
    Totals {
        time: matching.iter().map(|s| s.duration).sum(),
        segments: matching.iter().map(|s| (at(s.time), at(s.end()))).collect(),
    }
}

impl Row {
    fn new(ctx: &Context, horse: &Horse, analysis: &Analysis, modes: &[Span]) -> Self {
        let (sim, runner) = (ctx.sim, horse.index);
        let spans = &analysis.race_spans[runner];
        let runaway = ctx.is_runaway(runner);
        let passives = analysis.passives[runner];

        let mut bonus = passives;
        bonus.speed += physics::ground_speed_bonus(ctx.condition);
        bonus.power += physics::ground_power_bonus(ctx.surface, ctx.condition);
        let mut spurt = ctx.speed_input(horse, runaway, bonus);
        spurt.last_spurt = true;
        let spurt_target = spurt.target_speed().base;
        let guts = adjust_stat(horse.stats.guts, horse.mood, passives.guts);
        let observed = ctx.observed_spurt(&SpurtInput {
            runner,
            horse,
            spans,
            guts,
            power: adjust_stat(horse.stats.power, horse.mood, bonus.power),
            scaling: Scaling::of(horse, sim, analysis.team_stats[runner]),
            target_speed: spurt_target,
        });
        let reached = if observed.speed != 0.0 { observed.speed } else { spurt_target };

        let rushed = rushed_spans(ctx, runner, spans);
        let mut activation_counts = HashMap::new();
        for event in sim.skills_of(runner) {
            *activation_counts.entry(event.skill_id()).or_insert(0) += 1;
        }
        let mut row = Row {
            index: runner,
            finish_order: sim.results[runner].finish_order + 1,
            runaway,
            late_start: lost_first_frame(ctx, runner),
            spurt_target,
            spurt_target_truncated: spurt.spurt_speed_truncated(),
            hp_at_late_start: ctx.hp_at_late_start(runner),
            required_hp: physics::required_spurt_hp(
                ctx.distance,
                spurt_target,
                guts,
                physics::ground_hp_modifier(ctx.surface, ctx.condition),
            ),
            hp_outcome: ctx.hp_outcome(runner, guts, reached),
            observed,
            rushed_duration: rushed_duration(&rushed),
            rushed,
            restraint_worked: restraint_worked(ctx, runner, analysis.lottery.as_ref()),
            skill_points: skills::total_points(&horse.skills),
            activation_counts,
            positions: positions(ctx, runner),
            ..Row::default()
        };
        row.add_activations(ctx, spans);
        row.add_modes(ctx, modes);
        row
    }

    fn add_activations(&mut self, ctx: &Context, spans: &[Span]) {
        let (sim, runner) = (ctx.sim, self.index);
        let at = |time| sim.distance_at(runner, time);
        for event in sim.skills_of(runner) {
            let id = event.skill_id();
            let duration = skills::event_duration(event, ctx.distance);
            let instant =
                skills::base_time(id, None) <= 0 && event.duration_param().unwrap_or(0) <= 0;
            let start = at(event.time);
            let end = if instant { start } else { at(event.time + duration) };
            self.activations.push(Activation {
                skill: Some(id),
                name: Database::global().skill_name(id),
                time: Some(event.time),
                duration: if instant { 0.0 } else { duration },
                segments: vec![(start, end)],
                instant,
                icon: skills::def(id).map_or(0, |d| d.icon_id),
            });
        }
        for span in spans.iter().filter(|s| s.name == DUELING || s.name == SPOT_STRUGGLE) {
            if span.name == DUELING {
                self.dueling_time += span.duration;
            }
            self.activations.push(Activation {
                skill: None,
                name: span.name.to_string(),
                time: Some(span.time),
                duration: span.duration,
                segments: vec![(at(span.time), at(span.end()))],
                instant: false,
                icon: ICON_GOOD,
            });
        }
    }

    fn add_modes(&mut self, ctx: &Context, modes: &[Span]) {
        let downhill = self.measure_downhill(ctx);
        let up_names = [heuristics::PACE_UP, heuristics::SPEED_UP, heuristics::OVERTAKE];
        let up = mode_total(ctx, self.index, modes, &up_names);
        let down = mode_total(ctx, self.index, modes, &[heuristics::PACE_DOWN]);
        (self.pace_up_time, self.pace_down_time) = (up.time, down.time);
        for (name, icon, totals) in [
            ("Downhill Mode", ICON_GOOD, downhill),
            ("Pace Up Mode", ICON_GOOD, up),
            ("Pace Down Mode", ICON_BAD, down),
        ] {
            if totals.time > 0.0 {
                self.activations.push(Activation {
                    skill: None,
                    name: name.into(),
                    time: None,
                    duration: totals.time * MODE_TIME_SCALE,
                    segments: totals.segments,
                    instant: false,
                    icon,
                });
            }
        }
    }

    fn measure_downhill(&mut self, ctx: &Context) -> Totals {
        let frames = &ctx.sim.frames;
        let late = ctx.late_start();
        let mut segments: Vec<(f64, f64)> = Vec::new();
        let mut open = false;
        for i in 0..frames.len().saturating_sub(1) {
            let (now, next) = (&frames[i].horses[self.index], &frames[i + 1].horses[self.index]);
            let active = ctx.grade_at(now.distance) < 0.0
                && now.speed > 0
                && ctx.in_downhill_mode(i, self.index);
            if active {
                let dt = frames[i + 1].time - frames[i].time;
                let covered = next.distance - now.distance;
                let early = if next.distance <= late {
                    1.0
                } else if now.distance >= late || covered <= 0.0 {
                    0.0
                } else {
                    ((late - now.distance) / covered).clamp(0.0, 1.0)
                };
                self.downhill_time += dt;
                self.downhill_before_late += dt * early;
                self.downhill_late += dt * (1.0 - early);
                match segments.last_mut().filter(|_| open) {
                    Some(segment) => segment.1 = next.distance,
                    None => segments.push((now.distance, next.distance)),
                }
            }
            open = active;
        }
        Totals { time: self.downhill_time, segments }
    }
}

fn lost_first_frame(ctx: &Context, runner: usize) -> bool {
    let [first, second, ..] = &ctx.sim.frames[..] else { return false };
    let dt = second.time - first.time;
    let gain = f64::from(second.horses[runner].speed) / 100.0
        - f64::from(first.horses[runner].speed) / 100.0;
    dt > 0.0 && gain / dt < 0.0001
}

fn restraint_worked(ctx: &Context, runner: usize, lottery: Option<&Lottery>) -> bool {
    let groups = skills::activated_groups(ctx.sim, runner);
    let Some(&group) = groups.get(&RESTRAINT) else { return false };
    let modifier = skills::rush_chance_modifier(RESTRAINT, group);
    let roll = lottery.and_then(|l| l.rushed[runner]);
    modifier < 0.0
        && roll.is_some_and(|r| !r.rushed() && r.threshold - modifier > r.roll)
}

/// Out of HP and delayed or missing last spurts, as shown in the replay.
fn warning_spans(ctx: &Context, runner: usize) -> Vec<Span> {
    let frames = &ctx.sim.frames;
    let mut out: Vec<Span> = Vec::new();
    for pair in frames.windows(2) {
        if pair[1].horses[runner].hp != 0 {
            continue;
        }
        match out.last_mut().filter(|s| (pair[0].time - s.end()).abs() < 0.001) {
            Some(span) => span.duration = pair[1].time - span.time,
            None => out.push(Span::new(pair[0].time, pair[1].time - pair[0].time, "Out of HP")),
        }
    }
    let late = ctx.late_start();
    let start = ctx.last_spurt_start(runner);
    let name = if start == -1.0 {
        Some("No spurt".to_owned())
    } else {
        Some(start - late).filter(|&d| d > 4.0).map(|d| format!("{d:.2}m spurt delay"))
    };
    let reached = frames.iter().find(|f| f.horses[runner].distance >= late);
    if let (Some(name), Some(frame), true) = (name, reached, ctx.distance > 0.0) {
        out.push(Span::new(frame.time, 2.0, name));
    }
    out
}

fn before_finish(ctx: &Context, runner: usize, time: f64) -> bool {
    let finish = ctx.sim.results[runner].finish_time_raw;
    !(finish.is_finite() && finish > 0.0) || time < finish
}

fn add_hp_hits(ctx: &Context, rows: &mut [Row]) {
    let (sim, horses) = (ctx.sim, &ctx.race.horses);
    let late = ctx.late_start();
    for event in sim.events.iter().filter(|e| e.is_skill()) {
        let caster = event.runner();
        let Some(caster_row) = rows.iter().position(|r| r.index == caster) else { continue };
        let hit = |target: usize, ratio: f64, self_cost: bool| HpHit {
            skill: event.skill_id(),
            caster,
            time: event.time,
            ratio,
            hp: f64::from(sim.start_hp(target).unwrap_or(0)) * ratio,
            self_cost,
            late_race: sim.distance_at(target, event.time) >= late,
        };
        if before_finish(ctx, caster, event.time) {
            if let Some(ratio) = skills::self_drain_ratio(sim, horses, event) {
                rows[caster_row].hp_hits.push(hit(caster, ratio, true));
            }
        }
        let ratio = skills::hp_drain_ratio(event.skill_id(), event.group());
        if ratio <= 0.0 {
            continue;
        }
        for i in 0..rows.len() {
            let target = rows[i].index;
            if !before_finish(ctx, target, event.time)
                || !targeting(sim, horses, event, target).is_hit()
            {
                continue;
            }
            let hit = hit(target, ratio, false);
            let hp = hit.hp;
            rows[i].hp_hits.push(hit);
            let no_spare_hp = rows[i].spare_hp().is_some_and(|hp| hp <= 0.0);
            let ran_dry = rows[i].hp_outcome.is_some_and(|o| !o.finished_with_hp());
            if no_spare_hp || ran_dry {
                let impacts = &mut rows[caster_row].spurt_impacts;
                impacts.entry(event.skill_id()).or_default().push((target, hp));
            }
        }
    }
}

fn add_gaps(ctx: &Context, rows: &mut [Row]) {
    let mut order: Vec<usize> = (0..rows.len()).collect();
    order.sort_by_key(|&i| rows[i].finish_order);
    for pair in order.windows(2) {
        let ahead = ctx.sim.results[rows[pair[0]].index].finish_time_raw;
        let reached = ctx.sim.distance_at(rows[pair[1]].index, ahead);
        rows[pair[1]].gap_to_previous = Some((ctx.distance - reached).max(0.0));
    }
}

/// Analyses a race on the given course.
pub fn analyse(race: &Race, course: Option<i32>) -> Analysis {
    let ctx = Context::new(race, course);
    let count = ctx.runners();
    let career = if race.is_career() { physics::CAREER_STAT_BONUS } else { 0.0 };
    let passives = (0..count)
        .map(|i| {
            let mut stats = Stats::all(career);
            stats.add(skills::activated_passives(ctx.sim, i));
            stats
        })
        .collect();
    let race_spans = ctx.race_spans();
    let mut analysis = Analysis {
        course,
        distance: ctx.distance,
        lottery: lottery::compute(race),
        passives,
        team_stats: team_stats(race, count),
        warning_spans: (0..count).map(|i| warning_spans(&ctx, i)).collect(),
        lane_loss: tracks::lane_loss(ctx.sim, course),
        race_spans,
        ..Analysis::default()
    };
    // hakuraku estimates modes slightly differently for the table and for the
    // replay: only the first uses team stats, only the second the ground.
    let for_table = mode_spans(
        &ctx,
        &analysis.race_spans,
        &Options { passives: &analysis.passives, team_stats: &analysis.team_stats, condition: 0 },
    );
    analysis.mode_spans = mode_spans(
        &ctx,
        &analysis.race_spans,
        &Options {
            passives: &analysis.passives,
            team_stats: &vec![None; count],
            condition: ctx.condition,
        },
    );
    let mut rows: Vec<Row> = race
        .horses
        .iter()
        .map(|h| Row::new(&ctx, h, &analysis, &for_table[h.index]))
        .collect();
    if let Some(loss) = &analysis.lane_loss {
        let at_finish = tracks::lane_loss_at_finish(ctx.sim, loss);
        for row in &mut rows {
            row.lane_loss = Some(at_finish[row.index]);
        }
    }
    add_gaps(&ctx, &mut rows);
    add_hp_hits(&ctx, &mut rows);
    analysis.rows = rows;
    analysis
}

/// Resolves the course the way the site does, then analyses the race.
pub fn analyse_auto(race: &Race, now: u64) -> (Analysis, CourseSource) {
    let distance = race.sim.race_distance();
    let (course, source) = tracks::resolve_course(race.course_id, distance, now);
    (analyse(race, course), source)
}
