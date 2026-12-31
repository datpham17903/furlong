//! Dueling and spot struggle spans, observed last-spurt speed, HP outcome.

use std::borrow::Cow;
use std::collections::BTreeSet;

use crate::gamedata::{GameData, Slope};
use crate::physics::{self, adjust_stat, SpeedInput, Stats};
use crate::race::{Horse, Race};
use crate::sim::{event_type, HorseFrame, RaceSim, SimEvent};
use crate::skills::{self, Scaling};
use crate::targeting::{skills_targeting, targeting, Targeting};

/// A span of race time during which a runner was in some state.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub time: f64,
    pub duration: f64,
    pub name: Cow<'static, str>,
}

impl Span {
    pub fn new(time: f64, duration: f64, name: impl Into<Cow<'static, str>>) -> Self {
        Span { time, duration, name: name.into() }
    }
    pub fn end(&self) -> f64 {
        self.time + self.duration
    }
    pub fn contains(&self, time: f64) -> bool {
        time >= self.time && time < self.end()
    }
}

pub const DUELING: &str = "Dueling";
pub const SPOT_STRUGGLE: &str = "Spot Struggle";
pub const FRENZIED: &str = "Rushed (Frenzied)";

/// A race together with the course it is analysed on.
#[derive(Clone, Copy)]
pub struct Context<'a> {
    pub race: &'a Race,
    pub sim: &'a RaceSim,
    pub course: Option<i32>,
    pub distance: f64,
    pub surface: i32,
    pub condition: i32,
    pub slopes: &'static [Slope],
}

impl<'a> Context<'a> {
    pub fn new(race: &'a Race, course: Option<i32>) -> Self {
        let data = GameData::global();
        Context {
            race,
            sim: &race.sim,
            course,
            distance: race.sim.race_distance(),
            surface: data.surface(course),
            condition: race.ground_condition(),
            slopes: data.slopes(course),
        }
    }

    pub fn runners(&self) -> usize {
        self.sim.results.len()
    }

    pub fn slope_at(&self, distance: f64) -> Option<&'static Slope> {
        self.slopes.iter().find(|s| s.contains(distance))
    }

    pub fn grade_at(&self, distance: f64) -> f64 {
        self.slope_at(distance).map_or(0.0, |s| s.slope)
    }

    /// Start of the late race.
    pub fn late_start(&self) -> f64 {
        self.distance * 2.0 / 3.0
    }

    pub fn hp_at_late_start(&self, runner: usize) -> Option<f64> {
        let late = self.late_start();
        let frames = self.sim.frames.iter().filter_map(|f| f.horses.get(runner));
        frames.into_iter().find(|h| h.distance >= late).map(|h| f64::from(h.hp))
    }

    pub fn last_spurt_start(&self, runner: usize) -> f64 {
        self.sim.results.get(runner).map_or(-1.0, |r| r.last_spurt_start)
    }

    /// Speed formula inputs shared by all uses; adjust the rest per frame.
    pub fn speed_input(&self, horse: &Horse, runaway: bool, bonus: Stats) -> SpeedInput {
        let category = physics::distance_category(self.distance);
        SpeedInput {
            course_distance: self.distance,
            course: self.course,
            distance: self.distance,
            stats: horse.stats,
            strategy: horse.strategy(),
            distance_aptitude: horse.distance_aptitude_for(category),
            strategy_aptitude: horse.strategy_aptitude(runaway),
            mood: horse.mood,
            runaway,
            last_spurt: false,
            slope: 0.0,
            bonus,
            speed_buff: 0.0,
            spot_struggle: false,
            dueling: false,
            rush_boost: false,
        }
    }

    pub fn is_runaway(&self, runner: usize) -> bool {
        self.sim.skills_of(runner).any(|e| e.skill_id() == physics::RUNAWAY_SKILL)
    }
}

pub fn metres_per_second(horse: &HorseFrame) -> f64 {
    f64::from(horse.speed) / 100.0
}

/// A speed change with the time span it applies to.
struct TimedBonus {
    start: f64,
    end: f64,
    value: f64,
}

fn active_total(bonuses: &[TimedBonus], time: f64) -> f64 {
    bonuses.iter().filter(|b| time >= b.start && time < b.end).map(|b| b.value).sum()
}

const DECELERATING: f64 = -0.05;

struct Duel<'a> {
    ctx: Context<'a>,
    horse: &'a Horse,
    runaway: bool,
    passives: Stats,
    bonuses: Vec<TimedBonus>,
    has_full_spurt_hp: bool,
}

impl<'a> Duel<'a> {
    fn new(ctx: Context<'a>, horse: &'a Horse) -> Self {
        let runner = horse.index;
        let runaway = ctx.is_runaway(runner);
        let passives = skills::activated_passives(ctx.sim, runner);
        let scaling = Scaling::of(horse, ctx.sim, None);
        let mut bonuses: Vec<TimedBonus> = ctx
            .sim
            .skills_of(runner)
            .map(|e| {
                let level = horse.skill_level(e.skill_id());
                let value =
                    skills::speed_bonus(e.skill_id(), e.group(), level, Some(&scaling), None);
                let end = e.time + skills::event_duration(e, ctx.distance);
                TimedBonus { start: e.time, end, value }
            })
            .collect();
        bonuses.extend(
            skills_targeting(ctx.sim, &ctx.race.horses, runner)
                .filter(|(_, state)| state.is_hit())
                .map(|(e, _)| TimedBonus {
                    start: e.time,
                    end: e.time + skills::event_duration(e, ctx.distance),
                    value: -skills::speed_debuff(e.skill_id(), e.group()),
                }),
        );

        let mut spurt = ctx.speed_input(horse, runaway, passives);
        spurt.last_spurt = true;
        let guts = adjust_stat(horse.stats.guts, horse.mood, passives.guts);
        let required = physics::required_spurt_hp(
            ctx.distance,
            spurt.target_speed().base,
            guts,
            physics::ground_hp_modifier(ctx.surface, ctx.condition),
        );
        let has_full_spurt_hp = match (ctx.hp_at_late_start(runner), required) {
            (Some(hp), Some(required)) => hp >= required,
            _ => true,
        };
        Duel { ctx, horse, runaway, passives, bonuses, has_full_spurt_hp }
    }

    fn target_speed(&self, distance: f64, time: f64, dueling: bool) -> f64 {
        let spurt_start = self.ctx.last_spurt_start(self.horse.index);
        let mut input = self.ctx.speed_input(self.horse, self.runaway, self.passives);
        input.distance = distance;
        input.last_spurt = spurt_start > 0.0 && distance >= spurt_start;
        input.speed_buff = active_total(&self.bonuses, time);
        input.dueling = dueling;
        let mut speed = input.target_speed().base;
        let grade = self.ctx.grade_at(distance);
        if grade > 0.0 {
            let ground = physics::ground_power_bonus(self.ctx.surface, self.ctx.condition);
            let bonus = self.passives.power + ground;
            let power = adjust_stat(self.horse.stats.power, self.horse.mood, bonus);
            speed -= physics::uphill_penalty(grade, power);
        }
        speed
    }

    /// Whether the runner is ever again faster than without the duel.
    fn resumes_after(&self, from: usize, finish: f64) -> bool {
        let frames = &self.ctx.sim.frames;
        let runner = self.horse.index;
        for i in from + 1..frames.len() {
            let time = frames[i].time;
            let now = &frames[i].horses[runner];
            if time >= finish || now.distance > self.ctx.distance {
                return false;
            }
            let speed = metres_per_second(now);
            let slowing = |a: usize, b: usize| {
                let dt = frames[b].time - frames[a].time;
                let change = metres_per_second(&frames[b].horses[runner])
                    - metres_per_second(&frames[a].horses[runner]);
                dt > 0.0 && change / dt < DECELERATING
            };
            if slowing(i - 1, i) || (i + 1 < frames.len() && slowing(i, i + 1)) {
                continue;
            }
            let mut limit = self.target_speed(now.distance, time, false) + 0.02;
            let grade = self.ctx.grade_at(now.distance);
            if grade < 0.0 && self.ctx.in_downhill_mode(i, runner) {
                limit += physics::downhill_bonus(grade);
            }
            if speed > limit {
                return true;
            }
        }
        false
    }

    /// Whether the runner is too slow at frame `i` to still be dueling.
    fn has_ended(&self, i: usize, finish: f64, last_uphill: &mut f64) -> bool {
        let frames = &self.ctx.sim.frames;
        let runner = self.horse.index;
        let (time, now) = (frames[i].time, &frames[i].horses[runner]);
        let speed = metres_per_second(now);
        let next = frames.get(i + 1);
        let accel = next.map_or(0.0, |next| {
            let dt = next.time - time;
            let change = metres_per_second(&next.horses[runner]) - speed;
            if dt > 0.0 { change / dt } else { 0.0 }
        });
        let uphill = |distance| self.ctx.grade_at(distance) > 0.0;
        if uphill(now.distance) || next.is_some_and(|n| uphill(n.horses[runner].distance)) {
            *last_uphill = time;
        }
        // Speed is still recovering for a while after an uphill section.
        let near_uphill = time - *last_uphill <= 4.0;
        let spurting = now.distance > self.ctx.last_spurt_start(runner);
        (!spurting || self.has_full_spurt_hp)
            && !near_uphill
            && accel < 0.1
            && self.target_speed(now.distance, time, true) > speed + 0.2
            && !self.resumes_after(i, finish)
    }
}

impl Context<'_> {
    /// HP use well below normal on a downhill slope gives downhill mode away.
    pub fn in_downhill_mode(&self, frame: usize, runner: usize) -> bool {
        let frames = &self.sim.frames;
        let (Some(now), Some(next)) = (frames.get(frame), frames.get(frame + 1)) else {
            return false;
        };
        let (a, b) = (&now.horses[runner], &next.horses[runner]);
        let dt = next.time - now.time;
        if dt <= 0.0 {
            return false;
        }
        let rate = f64::from(a.hp - b.hp) / dt;
        let expected = physics::reference_hp_use(metres_per_second(a), self.distance);
        expected > 0.0 && rate > 0.0 && rate < expected * physics::DOWNHILL_HP_RATIO
    }

    fn duel_end(&self, runner: usize, start: f64, duel_starts: &[Option<f64>]) -> f64 {
        const MAX_GAP: f64 = 5.0;
        let frames = &self.sim.frames;
        let min_hp = f64::from(frames[0].horses[runner].hp) * 0.05;
        let last = self.sim.end_time();
        let raw_finish = self.sim.results[runner].finish_time_raw;
        let finish = if raw_finish > 0.0 { raw_finish } else { last };
        let duel = self.race.horse(runner).map(|horse| Duel::new(*self, horse));

        let first = frames.iter().position(|f| f.time >= start).unwrap_or(0);
        let mut last_uphill = f64::NEG_INFINITY;
        for (i, frame) in frames.iter().enumerate().skip(first) {
            if frame.time >= finish {
                return last.min(finish);
            }
            let now = &frame.horses[runner];
            if f64::from(now.hp) < min_hp {
                return frame.time;
            }
            let mut opponents = duel_starts
                .iter()
                .enumerate()
                .filter(|&(other, &began)| {
                    other != runner && began.is_some_and(|began| began <= frame.time)
                })
                .map(|(other, _)| (frame.horses[other].distance - now.distance).abs())
                .peekable();
            if opponents.peek().is_some() && opponents.all(|gap| gap >= MAX_GAP) {
                return frame.time;
            }
            if duel.as_ref().is_some_and(|d| d.has_ended(i, finish, &mut last_uphill)) {
                return frame.time;
            }
        }
        last.min(finish)
    }

    fn spot_struggle_duration(&self, runner: usize, start: f64) -> Option<f64> {
        let horse = self.race.horse(runner);
        let guts = horse.map_or(0.0, |h| h.stats.guts);
        let aptitude = horse.map_or(7, |h| h.style_aptitude_of(1));
        let from_guts =
            (700.0 * guts).sqrt() * 0.012 * physics::strategy_proficiency(aptitude);
        let limit = self.distance * 9.0 / 24.0;
        let frames = &self.sim.frames;
        let reached = frames.iter().find(|f| f.horses[runner].distance >= limit);
        let limit_time = reached.map_or(self.sim.end_time(), |f| f.time);
        (start < limit_time).then(|| from_guts.min(limit_time - start))
    }

    /// Dueling, spot struggle and rush-debuff spans of every runner.
    pub fn race_spans(&self) -> Vec<Vec<Span>> {
        let runners = self.runners();
        let mut spans = vec![Vec::new(); runners];
        if self.sim.frames.is_empty() {
            return spans;
        }
        let mut duel_starts = vec![None::<f64>; runners];
        for e in self.sim.events.iter().filter(|e| e.kind == event_type::COMPETE_FIGHT) {
            if let Some(start) = duel_starts.get_mut(e.runner()) {
                *start = Some(start.map_or(e.time, |s| s.min(e.time)));
            }
        }
        for event in &self.sim.events {
            let runner = event.runner();
            if event.is_skill() {
                let rushed = skills::rushed_debuff_secs(event.skill_id(), event.group());
                if rushed > 0.0 {
                    for (target, spans) in spans.iter_mut().enumerate() {
                        if targeting(self.sim, &self.race.horses, event, target).is_hit() {
                            spans.push(Span::new(event.time, rushed, FRENZIED));
                        }
                    }
                }
            }
            if runner >= runners {
                continue;
            }
            if event.kind == event_type::COMPETE_FIGHT {
                let duration = self.duel_end(runner, event.time, &duel_starts) - event.time;
                if duration > 0.0 {
                    spans[runner].push(Span::new(event.time, duration, DUELING));
                }
            } else if event.kind == event_type::COMPETE_TOP {
                if let Some(duration) = self.spot_struggle_duration(runner, event.time) {
                    spans[runner].push(Span::new(event.time, duration, SPOT_STRUGGLE));
                }
            }
        }
        spans
    }
}

/// How an observed speed was broken down.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpeedBreakdown {
    pub raw: f64,
    pub skills: Vec<(String, f64)>,
    pub debuffs: Vec<(String, f64)>,
    pub spot_struggle: f64,
    pub dueling: f64,
    pub uphill: f64,
    pub downhill: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ObservedSpurt {
    /// Highest last-spurt speed after removing all temporary effects; 0 if none.
    pub speed: f64,
    pub time: f64,
    pub breakdown: SpeedBreakdown,
}

pub struct SpurtInput<'a> {
    pub runner: usize,
    pub horse: &'a Horse,
    pub spans: &'a [Span],
    pub guts: f64,
    pub power: f64,
    pub scaling: Scaling,
    pub target_speed: f64,
}

struct AmbiguousDebuff {
    name: String,
    value: f64,
    nominal: bool,
}

const SPEED_TOLERANCE: f64 = 0.05 + 1e-9;
const TICK: f64 = 1.0 / 15.0;

impl Context<'_> {
    /// Best sampled last-spurt speed with skills, slopes and struggles removed.
    pub fn observed_spurt(&self, input: &SpurtInput) -> ObservedSpurt {
        let SpurtInput { runner, horse, spans, guts, power, ref scaling, target_speed } = *input;
        let frames = &self.sim.frames;
        let spurt_start = self.last_spurt_start(runner);
        let own: Vec<(&SimEvent, f64)> = self
            .sim
            .skills_of(runner)
            .map(|e| (e, skills::event_duration(e, self.distance)))
            .collect();
        let targeted: Vec<(&SimEvent, f64, f64, Targeting)> =
            skills_targeting(self.sim, &self.race.horses, runner)
                .filter(|(_, state)| *state != Targeting::Miss)
                .map(|(e, state)| {
                    let debuff = skills::speed_debuff(e.skill_id(), e.group());
                    (e, skills::event_duration(e, self.distance), debuff, state)
                })
                .filter(|&(_, _, debuff, _)| debuff != 0.0)
                .collect();
        let name = |id| crate::db::Database::global().skill_name(id);
        // The game shows speeds floored to centimetres per second.
        let shown_target =
            (target_speed != 0.0).then(|| ((target_speed + 1e-9) * 100.0).floor() / 100.0);
        let too_fast = |speed: f64| shown_target.is_some_and(|t| speed - t > SPEED_TOLERANCE);

        let mut best = ObservedSpurt::default();
        let mut last_duel_frame = -100isize;
        let mut last_duel_end = f64::NEG_INFINITY;
        let mut last_buff_drop = f64::NEG_INFINITY;
        let mut previous_buff = 0.0;
        let mut previous_keys = BTreeSet::new();

        for (i, frame) in frames.iter().enumerate() {
            let Some(now) = frame.horses.get(runner) else { continue };
            let speed = metres_per_second(now);
            if now.distance > self.distance || speed <= 0.0 {
                continue;
            }
            let time = frame.time;
            let previous = i.checked_sub(1).map(|p| (frames[p].time, &frames[p].horses[runner]));
            let next = frames.get(i + 1).map(|f| (f.time, &f.horses[runner]));
            let previous_time = previous.map_or(time, |(t, _)| t);
            let lane_moved = previous.is_some_and(|(_, h)| h.lane != now.lane);

            let mut buff = 0.0;
            let mut breakdown = SpeedBreakdown { raw: speed, ..Default::default() };
            let mut keys = BTreeSet::new();
            let mut lane_skills = Vec::new();
            for (order, &(event, duration)) in own.iter().enumerate() {
                let (id, group, end) = (event.skill_id(), event.group(), event.time + duration);
                if time >= event.time && time < end {
                    let later = skills::is_progressive(id).then(|| {
                        own[order + 1..]
                            .iter()
                            .filter(|(e, _)| e.time <= time + 1e-9 && e.time < end)
                            .count()
                    });
                    let level = horse.skill_level(id);
                    let bonus = skills::speed_bonus(id, group, level, Some(scaling), later);
                    if bonus != 0.0 {
                        buff += bonus;
                        breakdown.skills.push((name(id), bonus));
                        keys.insert((id, event.time.to_bits()));
                    }
                }
                // Lane movement is seen over the interval since the last frame,
                // so test the lane skill against that whole interval.
                if skills::has_effect(id, group, skills::EFFECT_LANE_MOVE)
                    && event.time <= time
                    && end > previous_time
                {
                    lane_skills.push(name(id));
                }
            }
            let tracked_buff = buff;
            if !lane_skills.is_empty() && lane_moved {
                let bonus = (0.0002 * power).sqrt();
                buff += bonus;
                breakdown.skills.push((format!("Type 28 ({})", lane_skills.join(", ")), bonus));
            }

            let mut ambiguous = Vec::new();
            for &(event, duration, value, state) in &targeted {
                let end = event.time + duration;
                let in_window = time >= event.time && time < end;
                let nominal = in_window && state.is_hit();
                let unsure_end =
                    time >= event.time && (time - end).abs() <= TICK && state.is_hit();
                if (state.is_ambiguous() && in_window) || unsure_end {
                    ambiguous.push(AmbiguousDebuff { name: name(event.skill_id()), value, nominal });
                } else if nominal {
                    buff -= value;
                    breakdown.debuffs.push((name(event.skill_id()), value));
                }
            }

            let buff_ended = previous_keys.iter().any(|key| !keys.contains(key));
            if i > 0 && (tracked_buff < previous_buff - 1e-6 || buff_ended) {
                last_buff_drop = time;
            }
            previous_buff = tracked_buff;
            previous_keys = keys;

            let mut dueling = false;
            let mut ended_duel = f64::NEG_INFINITY;
            for span in spans {
                if span.contains(time) {
                    if span.name == SPOT_STRUGGLE {
                        let bonus = physics::spot_struggle_bonus(guts);
                        buff += bonus;
                        breakdown.spot_struggle += bonus;
                    } else if span.name == DUELING {
                        let bonus = physics::dueling_bonus(guts);
                        buff += bonus;
                        breakdown.dueling += bonus;
                        dueling = true;
                    }
                } else if time >= span.end() && span.name == DUELING {
                    ended_duel = ended_duel.max(span.end());
                }
            }

            let mut after_duel = false;
            if dueling {
                last_duel_frame = i as isize;
            } else {
                last_duel_end = last_duel_end.max(ended_duel);
                if i as isize - last_duel_frame <= 2 {
                    continue;
                }
                after_duel = time - last_duel_end <= 1.5;
            }
            // Raw speed lags behind a falling target speed.
            if time - last_buff_drop <= 0.5 {
                continue;
            }

            let distance = now.distance;
            let grade = self.grade_at(distance);
            let past_downhill = |from: f64, to: f64| {
                self.slopes.iter().find(|s| {
                    s.slope < 0.0 && distance >= s.end() + from && distance < s.end() + to
                })
            };
            if grade > 0.0 {
                let was_uphill = previous.is_some_and(|(_, h)| {
                    self.slopes.iter().any(|s| s.slope > 0.0 && s.contains(h.distance))
                });
                if !was_uphill {
                    continue;
                }
                if power > 0.0 {
                    breakdown.uphill = physics::uphill_penalty(grade, power);
                    buff -= breakdown.uphill;
                }
            }
            let spurting = spurt_start > 0.0 && distance >= spurt_start;
            // Sampled speed keeps the downhill bonus a little past the slope.
            let downhill = match grade {
                g if g < 0.0 => g,
                0.0 => past_downhill(0.0, 10.0).map_or(0.0, |s| s.slope),
                _ => 0.0,
            };
            if downhill < 0.0 && (spurting || self.in_downhill_mode(i, runner)) {
                breakdown.downhill = physics::downhill_bonus(downhill);
                buff += breakdown.downhill;
            }

            let slowing = |a: (f64, &HorseFrame), b: (f64, &HorseFrame)| {
                let dt = b.0 - a.0;
                let change = metres_per_second(b.1) - metres_per_second(a.1);
                dt > 0.0 && change / dt < DECELERATING
            };
            if previous.is_some_and(|p| slowing(p, (time, now)))
                || next.is_some_and(|n| slowing((time, now), n))
            {
                continue;
            }

            // Use the one combination of unsure debuffs that explains the speed.
            let mut selected: Vec<bool> = ambiguous.iter().map(|d| d.nominal).collect();
            if let Some(target) = shown_target {
                if spurting && (1..=12).contains(&ambiguous.len()) {
                    let matches = |mask: &u32| {
                        let debuff: f64 = ambiguous
                            .iter()
                            .enumerate()
                            .filter(|(bit, _)| mask & (1 << bit) != 0)
                            .map(|(_, d)| d.value)
                            .sum();
                        (speed - (buff - debuff) - target).abs() <= SPEED_TOLERANCE
                    };
                    let mut masks = (0..1u32 << ambiguous.len()).filter(matches);
                    if let (Some(mask), None) = (masks.next(), masks.next()) {
                        for (bit, chosen) in selected.iter_mut().enumerate() {
                            *chosen = mask & (1 << bit) != 0;
                        }
                    }
                }
            }
            let unsure = !ambiguous.is_empty();
            for (debuff, chosen) in ambiguous.into_iter().zip(selected) {
                if chosen {
                    buff -= debuff.value;
                    breakdown.debuffs.push((debuff.name, debuff.value));
                }
            }

            let adjusted = speed - buff;
            if !spurting {
                continue;
            }
            if too_fast(adjusted) {
                let slope_fringe = grade == 0.0 && past_downhill(10.0, 11.0).is_some();
                let lane_fringe = !lane_skills.is_empty() && !lane_moved;
                if slope_fringe || unsure || after_duel || lane_fringe {
                    continue;
                }
            }
            if after_duel {
                let stable = |other: Option<(f64, &HorseFrame)>| {
                    other.is_some_and(|(_, h)| (metres_per_second(h) - speed).abs() <= 0.02)
                };
                if !stable(previous) && !stable(next) {
                    continue;
                }
            }
            if adjusted > best.speed {
                best = ObservedSpurt { speed: adjusted, time, breakdown };
            }
        }
        best
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HpOutcome {
    /// Ran out of HP `distance` metres before the goal.
    Died { distance: f64, deficit: f64, start_hp: f64 },
    Survived { hp: f64, start_hp: f64 },
}

impl HpOutcome {
    pub fn start_hp(&self) -> f64 {
        match *self {
            HpOutcome::Died { start_hp, .. } | HpOutcome::Survived { start_hp, .. } => start_hp,
        }
    }
    pub fn finished_with_hp(&self) -> bool {
        matches!(*self, HpOutcome::Survived { hp, .. } if hp > 0.0)
    }
}

impl Context<'_> {
    pub fn hp_outcome(&self, runner: usize, guts: f64, spurt_speed: f64) -> Option<HpOutcome> {
        let frames = &self.sim.frames;
        let start_hp = f64::from(self.sim.start_hp(runner)?);
        let empty = frames.iter().map(|f| &f.horses[runner]).find(|h| h.hp == 0);
        if let Some(at) = empty.filter(|h| h.distance < self.distance - 0.1) {
            let distance = self.distance - at.distance;
            let speed = if spurt_speed > 0.0 { spurt_speed } else { 20.0 };
            let excess = speed - physics::base_speed(self.distance) + 12.0;
            let per_second = 20.0 * excess.powi(2) / 144.0 * physics::guts_hp_modifier(guts);
            let deficit = distance / speed * per_second;
            return Some(HpOutcome::Died { distance, deficit, start_hp });
        }
        let hp = f64::from(frames.last()?.horses[runner].hp);
        Some(HpOutcome::Survived { hp, start_hp })
    }
}
