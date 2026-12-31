//! Infers position-keep modes and downhill mode from sampled speed and HP.
//! The replay does not record either, so this is an estimate.

use crate::analysis::{metres_per_second, Context, Span, DUELING, SPOT_STRUGGLE};
use crate::gamedata::Slope;
use crate::physics::{self, Stats};
use crate::race::Horse;
use crate::skills::{self, Scaling};

pub const PACE_UP: &str = "Pace Up";
pub const PACE_DOWN: &str = "Pace Down";
pub const SPEED_UP: &str = "Speed Up";
pub const OVERTAKE: &str = "Overtake";
pub const DOWNHILL: &str = "Downhill Mode";

const MIN_DURATION: f64 = 0.1;
/// Leeway around the position-keep range, in metres.
const RANGE_LEEWAY: f64 = 0.5;
const EARLY_RACE: f64 = 2.0;

/// HP use between two frames compared with the reference.
#[derive(Clone, Copy)]
struct Interval {
    start: f64,
    end: f64,
    end_distance: f64,
    loss: f64,
    expected: f64,
    ratio: f64,
    downhill: bool,
    recovery: bool,
}

struct Buff {
    start: f64,
    end: f64,
    speed: f64,
}

struct Runner<'a> {
    index: usize,
    horse: &'a Horse,
    runaway: bool,
    bonus: Stats,
    buffs: Vec<Buff>,
    recoveries: Vec<f64>,
    /// `(time, HP)` lost to opponents' skills or own costs.
    drains: Vec<(f64, f64)>,
    spans: &'a [Span],
    spurt_start: f64,
    history: Vec<Interval>,
    mode: Option<(&'static str, f64, f64)>,
    downhill_since: Option<f64>,
    out: Vec<Span>,
}

impl Runner<'_> {
    fn front(&self) -> bool {
        self.horse.strategy() == 1 || self.runaway
    }

    fn close_mode(&mut self, time: f64) {
        if let Some((name, start, _)) = self.mode.take() {
            if time - start > MIN_DURATION {
                self.out.push(Span::new(start, time - start, name));
            }
        }
    }

    fn set_downhill(&mut self, active: bool, time: f64) {
        match (self.downhill_since, active) {
            (None, true) => self.downhill_since = Some(time),
            (Some(start), false) => {
                self.downhill_since = None;
                if time - start > MIN_DURATION {
                    self.out.push(Span::new(start, time - start, DOWNHILL));
                }
            }
            _ => {}
        }
    }

    fn sped_up_during(&self, start: f64, end: f64) -> bool {
        self.buffs.iter().any(|b| b.speed > 0.0 && b.start < end && b.end > start)
    }

    fn add_pace_down(&mut self, start: f64, end: f64) {
        if end - start < MIN_DURATION {
            return;
        }
        let overlapping =
            self.out.iter_mut().find(|s| s.name == PACE_DOWN && s.time < end && s.end() > start);
        match overlapping {
            Some(span) => {
                let (from, to) = (span.time.min(start), span.end().max(end));
                (span.time, span.duration) = (from, to - from);
            }
            None => self.out.push(Span::new(start, end - start, PACE_DOWN)),
        }
    }

    /// A short pace-down pulse can be split over two frame intervals, neither
    /// of which shows the full drop in HP use. Only judged for the pacemaker
    /// of races without a front runner.
    fn detect_split_pace_down(&mut self, now: Interval, keep_end: f64) {
        let Some(&before) = self.history.last() else { return };
        let lead_in = self.history.len().checked_sub(2).map(|i| self.history[i]);
        let clean = |i: &Interval| {
            i.end_distance < keep_end
                && i.expected >= 6.0
                && !i.downhill
                && !i.recovery
                && i.ratio > 0.72
                && i.ratio < 0.98
        };
        if before.end != now.start || !clean(&before) || !clean(&now) {
            return;
        }
        if lead_in.is_some_and(|l| l.ratio < 0.90 && !self.sped_up_during(l.start, l.end)) {
            return;
        }
        // HP is an integer, so allow for one point of rounding.
        let ratio = (before.loss + now.loss + 1.0) / (before.expected + now.expected);
        let share = |ratio: f64| ((1.0 - ratio) / 0.4).max(0.0);
        let duration = share(ratio) * (now.end - before.start);
        let occupied =
            |i: &Interval| share((i.loss + 1.0) / i.expected) * (i.end - i.start);
        let start = before.end - occupied(&before);
        let end = now.start + occupied(&now);
        if ratio <= 0.98 && duration >= 0.15 && end > start && !self.sped_up_during(start, end) {
            self.add_pace_down(start, end);
        }
    }
}

/// Options that differ between hakuraku's table and its replay.
pub struct Options<'a> {
    /// Passive stat bonuses per runner, including the career bonus.
    pub passives: &'a [Stats],
    pub team_stats: &'a [Option<Stats>],
    /// Ground condition for the power penalty; 0 if unknown.
    pub condition: i32,
}

/// Position-keep and downhill spans of every runner.
pub fn mode_spans(ctx: &Context, race_spans: &[Vec<Span>], options: &Options) -> Vec<Vec<Span>> {
    let sim = ctx.sim;
    let frames = &sim.frames;
    let count = ctx.runners();
    if frames.len() < 2 || ctx.distance <= 0.0 {
        return vec![Vec::new(); count];
    }
    let ground_power = physics::ground_power_bonus(ctx.surface, options.condition);
    let keep_end = 10.0 / 24.0 * ctx.distance;

    let mut drains: Vec<Vec<(f64, f64)>> = vec![Vec::new(); count];
    for event in sim.events.iter().filter(|e| e.is_skill()) {
        let max_hp = |i: usize| f64::from(sim.start_hp(i).unwrap_or(0));
        if let Some(ratio) = skills::self_drain_ratio(sim, &ctx.race.horses, event) {
            if ratio > 0.0 {
                let caster = event.runner();
                if let Some(drains) = drains.get_mut(caster) {
                    drains.push((event.time, max_hp(caster) * ratio));
                }
            }
        }
        let ratio = skills::hp_drain_ratio(event.skill_id(), event.group());
        if ratio > 0.0 {
            for (target, drains) in drains.iter_mut().enumerate() {
                let state = crate::targeting::targeting(sim, &ctx.race.horses, event, target);
                if state.is_hit() && max_hp(target) > 0.0 {
                    drains.push((event.time, max_hp(target) * ratio));
                }
            }
        }
    }

    let mut runners: Vec<Runner> = ctx
        .race
        .horses
        .iter()
        .map(|horse| {
            let index = horse.index;
            let scaling = Scaling::of(horse, sim, options.team_stats[index]);
            let mut bonus = options.passives[index];
            bonus.power += ground_power;
            let buffs = sim.skills_of(index).map(|e| {
                let level = horse.skill_level(e.skill_id());
                Buff {
                    start: e.time,
                    end: e.time + skills::event_duration(e, ctx.distance),
                    speed: skills::speed_bonus(
                        e.skill_id(),
                        e.group(),
                        level,
                        Some(&scaling),
                        None,
                    ),
                }
            });
            Runner {
                index,
                horse,
                runaway: ctx.is_runaway(index),
                bonus,
                buffs: buffs.collect(),
                recoveries: sim
                    .skills_of(index)
                    .filter(|e| skills::recovers_hp(e.skill_id()))
                    .map(|e| e.time)
                    .collect(),
                drains: std::mem::take(&mut drains[index]),
                spans: &race_spans[index],
                spurt_start: ctx.last_spurt_start(index),
                history: Vec::new(),
                mode: None,
                downhill_since: None,
                out: Vec::new(),
            }
        })
        .collect();

    // Without a front runner the frontmost style's lowest gate sets the pace.
    let pacemaker = if runners.iter().any(Runner::front) {
        None
    } else {
        runners
            .iter()
            .min_by_key(|r| (r.horse.strategy(), r.horse.gate.unwrap_or(999)))
            .map(|r| r.index)
    };

    for f in 0..frames.len() - 1 {
        let dt = frames[f + 1].time - frames[f].time;
        if dt <= 0.0 {
            continue;
        }
        let leader = frames[f].horses.iter().map(|h| h.distance).fold(0.0, f64::max);
        for runner in &mut runners {
            step(ctx, runner, f, leader, keep_end, pacemaker);
        }
    }

    let end = sim.end_time();
    let mut out = vec![Vec::new(); count];
    for mut runner in runners {
        runner.close_mode(end);
        runner.set_downhill(false, end);
        out[runner.index] = runner.out;
    }
    out
}

fn step(
    ctx: &Context,
    runner: &mut Runner,
    f: usize,
    leader: f64,
    keep_end: f64,
    pacemaker: Option<usize>,
) {
    let (frame, next_frame) = (&ctx.sim.frames[f], &ctx.sim.frames[f + 1]);
    let (time, next_time) = (frame.time, next_frame.time);
    let dt = next_time - time;
    let (now, next) = (&frame.horses[runner.index], &next_frame.horses[runner.index]);
    let distance = now.distance;
    let past_keep = distance >= keep_end;
    if past_keep {
        runner.close_mode(time);
    }

    let speed = metres_per_second(now);
    let next_speed = metres_per_second(next);
    let accel = (next_speed - speed) / dt;
    let drained: f64 =
        runner.drains.iter().filter(|(t, _)| *t > time && *t <= next_time).map(|d| d.1).sum();
    let loss = (f64::from(now.hp - next.hp) - drained).max(0.0);
    let rate = loss / dt;

    let slope: Option<&Slope> = ctx.slope_at(distance);
    let grade = slope.map_or(0.0, |s| s.slope);
    let active = runner.buffs.iter().filter(|b| time >= b.start && time < b.end);
    let buff: f64 = active.map(|b| b.speed).sum();
    let in_span = |name: &str| runner.spans.iter().any(|s| s.name == name && s.contains(time));

    let mut input = ctx.speed_input(runner.horse, runner.runaway, runner.bonus);
    input.distance = distance;
    input.last_spurt = runner.spurt_start > 0.0 && distance >= runner.spurt_start;
    input.slope = grade;
    input.speed_buff = buff;
    input.spot_struggle = in_span(SPOT_STRUGGLE);
    input.dueling = in_span(DUELING);
    input.rush_boost = now.temptation == 4;
    let mut target = input.target_speed();
    let mut max = target.max;

    // Shortly before an uphill section ends, allow the speed that follows.
    if let Some(slope) = slope.filter(|s| s.slope > 0.0 && s.end() - distance < 25.0) {
        input.slope = ctx.grade_at(slope.end());
        max = max.max(input.target_speed().max);
    }

    // The lower endpoint gives a cautious estimate of normal HP use.
    let expected = physics::reference_hp_use(speed.min(next_speed), ctx.distance);
    let hp_ratio = if expected > 0.0 && rate > 0.0 { rate / expected } else { 1.0 };

    let unbuffed = target.base - buff;
    let mut downhill = false;
    let mut downhill_bonus = 0.0;
    if grade < 0.0 {
        downhill_bonus = physics::downhill_bonus(grade);
        if hp_ratio < physics::DOWNHILL_HP_RATIO {
            downhill = hp_ratio < physics::DOWNHILL_HP_RATIO_STRONG || {
                // Compare with the speeds expected with and without the bonus.
                let normal = [
                    target.base,
                    unbuffed * physics::PACE_UP + buff,
                    unbuffed * physics::PACE_DOWN + buff,
                ];
                let gap = |extra: f64| {
                    normal.iter().map(|n| (speed - (n + extra)).abs()).fold(f64::MAX, f64::min)
                };
                gap(downhill_bonus) <= gap(0.0)
                    || (speed - target.base).abs() >= 0.2
                    || (speed - (target.base + downhill_bonus)).abs() <= 0.2
            };
        }
    }
    if downhill {
        max += downhill_bonus;
        target.min += downhill_bonus;
    }
    if past_keep {
        runner.set_downhill(downhill, time);
        return;
    }

    let front = runner.front();
    let behind = leader - distance;
    let range = physics::position_keep_range(runner.horse.strategy(), ctx.distance);
    let can_pace_up = !front && range.is_some_and(|(_, max)| behind > max - RANGE_LEEWAY);
    let can_pace_down = !front && range.is_some_and(|(min, _)| behind < min + RANGE_LEEWAY);
    let is_pacemaker = pacemaker == Some(runner.index);

    let (low, high) = (distance.min(next.distance), distance.max(next.distance));
    let interval = Interval {
        start: time,
        end: next_time,
        end_distance: next.distance,
        loss,
        expected: expected * dt,
        ratio: if expected > 0.0 { loss / (expected * dt) } else { 1.0 },
        downhill: ctx.slopes.iter().any(|s| s.slope < 0.0 && high >= s.start && low < s.end()),
        recovery: runner.recoveries.iter().any(|&t| t >= time - 2.0 && t <= next_time + 2.0),
    };
    if runner.horse.strategy() == 2 && is_pacemaker && time >= EARLY_RACE && can_pace_down {
        runner.detect_split_pace_down(interval, keep_end);
    }
    runner.history.push(interval);
    if runner.history.len() > 3 {
        runner.history.remove(0);
    }

    let mut fast = speed > max * 1.02 || (speed > max && accel > 0.2);
    if fast && downhill {
        // `target.base` excludes the downhill bonus.
        fast = if front {
            let bare = unbuffed - downhill_bonus;
            let with = |factor: f64| bare * factor + buff + downhill_bonus;
            speed > with(1.0) * 1.02
                || (speed - with(physics::PACE_UP)).abs() < 0.3
                || (speed - with(physics::OVERTAKE)).abs() < 0.3
        } else {
            let pace_up = unbuffed * physics::PACE_UP + buff + downhill_bonus;
            speed > (target.max + downhill_bonus) * 1.02
                || ((speed - pace_up).abs() < 0.3 && accel > 0.2)
        };
    }
    if accel < -0.2 && speed < max * 1.005 {
        fast = false;
    }

    let extra = if downhill { downhill_bonus } else { 0.0 };
    let pace_down_speed = target.base * physics::PACE_DOWN + buff + extra;
    let hp_limit = if downhill {
        physics::DOWNHILL_HP_RATIO_PACE_DOWN
    } else {
        physics::DOWNHILL_HP_RATIO
    };
    let low_hp_use = hp_ratio < hp_limit;
    let early = time < EARLY_RACE && !front && !is_pacemaker;
    let mut slow = buff <= 0.0
        && if early {
            speed < pace_down_speed * 1.15
        } else {
            low_hp_use
                && ((!downhill
                    && accel < 0.2
                    && (speed < target.min * 0.98 || (speed < target.min && accel < -0.2)))
                    || (!front && speed < pace_down_speed * 1.06 && accel < 0.5))
        };
    if (accel > 0.2 && speed > pace_down_speed * 1.02)
        || (!low_hp_use && speed > pace_down_speed * 1.06)
    {
        slow = false;
    }

    match runner.mode {
        Some((PACE_DOWN, _, last)) => {
            if slow {
                runner.mode.as_mut().unwrap().2 = time;
            } else {
                // A speed skill ends pace down at its exact activation time.
                let skill_start = runner
                    .buffs
                    .iter()
                    .filter(|b| buff > 0.0 && b.speed > 0.0 && b.start > last && b.start <= time)
                    .map(|b| b.start)
                    .reduce(f64::min);
                runner.close_mode(skill_start.unwrap_or(time));
            }
        }
        Some(_) => {
            if !fast {
                runner.close_mode(time);
            }
        }
        None => {
            let name = if fast && front {
                Some(if (distance - leader).abs() < 0.05 { SPEED_UP } else { OVERTAKE })
            } else if fast && can_pace_up {
                Some(PACE_UP)
            } else if slow && !front && can_pace_down {
                Some(PACE_DOWN)
            } else {
                None
            };
            runner.mode = name.map(|name| (name, time, time));
        }
    }
    runner.set_downhill(downhill, time);
}
