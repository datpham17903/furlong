//! Skill effects, durations, point costs and HP drains.

use std::collections::{BTreeSet, HashMap};

use crate::db::{ConditionGroup, Database, Skill, SkillEffect};
use crate::physics::Stats;
use crate::race::{CharaSkill, Horse};
use crate::sim::{RaceSim, SimEvent};
use crate::targeting::targeting;

mod effect {
    pub const RECOVERY: i32 = 9;
    pub const RUSHED: i32 = 13;
    pub const SPEED_DEBUFF: i32 = 21;
    pub const CURRENT_SPEED: i32 = 22;
    pub const TARGET_SPEED: i32 = 27;
    pub const LANE_MOVE: i32 = 28;
    pub const RUSH_CHANCE: i32 = 29;
}
pub use effect::LANE_MOVE as EFFECT_LANE_MOVE;

pub fn is_base_unique(id: i32) -> bool {
    (10_000..20_000).contains(&id) || (100_000..200_000).contains(&id)
}

pub fn is_inherited_unique(id: i32) -> bool {
    (900_000..1_000_000).contains(&id)
}

/// Id of the unique skill that belongs to a card, or -1.
pub fn owned_unique(card_id: i32) -> i32 {
    let digits = card_id.to_string();
    if digits.len() < 4 || !digits.starts_with('1') {
        return -1;
    }
    let (chara, variation) = digits[1..].split_at(digits.len() - 3);
    let chara: i32 = chara.parse().unwrap_or(0);
    let variation: i32 = variation.parse().unwrap_or(0);
    100_000 + 10_000 * (variation - 1) + chara * 10 + 1
}

/// Skill data; inherited uniques fall back to the original skill.
pub fn def(id: i32) -> Option<&'static Skill> {
    let skills = &Database::global().skills;
    skills.get(&id).or_else(|| {
        is_inherited_unique(id).then(|| skills.get(&(id - 800_000))).flatten()
    })
}

/// The condition group that fired; the first when the index is unusable.
fn fired_group(id: i32, group: Option<i32>) -> Option<&'static ConditionGroup> {
    let groups = &def(id)?.groups;
    group
        .and_then(|index| groups.get(usize::try_from(index).ok()?))
        .or(groups.first())
}

fn fired_effects(id: i32, group: Option<i32>) -> &'static [SkillEffect] {
    fired_group(id, group).map_or(&[], |g| &g.effects)
}

/// Effects of the fired group, or of every group if it is unknown.
fn relevant_effects(id: i32, group: Option<i32>) -> impl Iterator<Item = &'static SkillEffect> {
    let groups: &[ConditionGroup] = match group {
        Some(_) => fired_group(id, group).map_or(&[], std::slice::from_ref),
        None => def(id).map_or(&[], |d| &d.groups),
    };
    groups.iter().flat_map(|g| &g.effects)
}

fn scaled(effect: &SkillEffect) -> f64 {
    f64::from(effect.value) / 10000.0
}

/// Stat bonuses of a passive.
pub fn passive_stats(id: i32, group: Option<i32>) -> Stats {
    let mut stats = Stats::default();
    for effect in relevant_effects(id, group) {
        let value = scaled(effect);
        match effect.kind {
            1 => stats.speed += value,
            2 => stats.stamina += value,
            3 => stats.power += value,
            4 => stats.guts += value,
            5 => stats.wisdom += value,
            _ => {}
        }
    }
    stats
}

pub fn rush_chance_modifier(id: i32, group: Option<i32>) -> f64 {
    relevant_effects(id, group)
        .filter(|e| e.kind == effect::RUSH_CHANCE)
        .map(scaled)
        .sum()
}

/// Everything a skill's strength can depend on besides its data.
#[derive(Debug, Clone, Copy, Default)]
pub struct Scaling {
    pub stats: Stats,
    pub fan_count: Option<f64>,
    pub green_skills: usize,
    /// Summed, mood-adjusted stats of the runner's team.
    pub team: Option<Stats>,
}

impl Scaling {
    pub fn of(horse: &Horse, sim: &RaceSim, team: Option<Stats>) -> Self {
        Scaling {
            stats: horse.stats,
            fan_count: horse.fan_count,
            green_skills: count_green_skills(sim, horse.index),
            team,
        }
    }
}

fn is_green(id: i32) -> bool {
    def(id).is_some_and(|d| {
        d.groups.iter().flat_map(|g| &g.effects).any(|e| (1..=5).contains(&e.kind))
    })
}

fn count_green_skills(sim: &RaceSim, runner: usize) -> usize {
    let green: BTreeSet<i32> = sim
        .skills_of(runner)
        .filter(|e| e.time.abs() <= 1e-9 && is_green(e.skill_id()))
        .map(SimEvent::skill_id)
        .collect();
    green.len()
}

fn tier(value: f64, limits: [f64; 4]) -> f64 {
    const MULTIPLIERS: [f64; 5] = [0.8, 0.9, 1.0, 1.1, 1.2];
    MULTIPLIERS[limits.iter().take_while(|&&limit| value >= limit).count()]
}

fn special_scaling(id: i32, speed: f64, scaling: &Scaling) -> f64 {
    match id {
        210_011 | 210_012 | 210_021 | 210_022 | 210_031 | 210_032 | 210_041 | 210_042 | 210_051
        | 210_052 => {
            let total = scaling.team.map(|team| match id / 10 % 10 {
                1 => team.speed,
                2 => team.stamina,
                3 => team.power,
                4 => team.guts,
                _ => team.wisdom,
            });
            speed * total.map_or(1.0, |t| tier(t, [1200.0, 1800.0, 2600.0, 3600.0]))
        }
        210_081 | 210_082 => {
            speed * tier(scaling.stats.highest(), [600.0, 800.0, 1000.0, 1100.0])
        }
        210_071 | 210_072 => {
            let fans = scaling.fan_count.unwrap_or(f64::INFINITY);
            speed * tier(fans, [20_000.0, 50_000.0, 100_000.0, 160_000.0])
        }
        // Part of the effect scales with the number of green skills activated.
        100_981 => {
            let steps = match scaling.green_skills {
                0..=2 => 0.0,
                3 | 4 => 1.0,
                5 => 2.0,
                _ => 3.0,
            };
            speed - 0.05 + 0.05 * steps
        }
        _ => speed,
    }
}

/// Uniques that gain speed with every later activation, up to three times:
/// `(base, increment)`.
fn progressive(id: i32) -> Option<(f64, f64)> {
    match id {
        110_351 => Some((0.25, 0.05)),
        910_351 => Some((0.05, 0.05)),
        _ => None,
    }
}

pub fn is_progressive(id: i32) -> bool {
    progressive(id).is_some()
}

/// Speed a skill adds while active, in m/s.
///
/// `later_activations` is only used by the progressive uniques.
pub fn speed_bonus(
    id: i32,
    group: Option<i32>,
    level: Option<i32>,
    scaling: Option<&Scaling>,
    later_activations: Option<usize>,
) -> f64 {
    match id {
        210_061 => return 0.3,
        210_062 => return 0.06,
        _ => {}
    }
    if fired_group(id, group).is_none() {
        return 0.0;
    }
    let mut speed = match (progressive(id), later_activations) {
        (Some((base, step)), Some(count)) => base + step * count.min(3) as f64,
        _ => fired_effects(id, group)
            .iter()
            .filter(|e| matches!(e.kind, effect::CURRENT_SPEED | effect::TARGET_SPEED))
            .map(scaled)
            .sum(),
    };
    if speed <= 0.0 {
        return speed;
    }
    if id < 200_000 {
        const LEVELS: [f64; 6] = [1.0, 1.01, 1.04, 1.07, 1.10, 1.13];
        speed *= LEVELS[(level.unwrap_or(1).clamp(1, 6) - 1) as usize];
    }
    let unknown = Scaling::default();
    match scaling {
        Some(scaling) => special_scaling(id, speed, scaling),
        // Without the runner's data stat-based skills count as unscaled.
        None if matches!(id, 210_081 | 210_082) => speed,
        None => special_scaling(id, speed, &unknown),
    }
}

/// Speed an opponent's skill takes away, in m/s.
pub fn speed_debuff(id: i32, group: Option<i32>) -> f64 {
    fired_effects(id, group)
        .iter()
        .filter(|e| e.kind == effect::SPEED_DEBUFF)
        .map(|e| scaled(e).abs())
        .sum()
}

pub fn has_effect(id: i32, group: Option<i32>, kind: i32) -> bool {
    relevant_effects(id, group).any(|e| e.kind == kind)
}

/// Whether hitting an opponent with this skill harms them.
pub fn is_debuff(id: i32, group: Option<i32>) -> bool {
    fired_effects(id, group).iter().any(|e| e.value < 0 || e.kind == effect::RUSHED)
}

pub fn recovers_hp(id: i32) -> bool {
    def(id).is_some_and(|d| {
        d.groups.iter().flat_map(|g| &g.effects).any(|e| e.kind == effect::RECOVERY && e.value > 0)
    })
}

/// How long a rush-inducing debuff keeps its target rushed.
pub fn rushed_debuff_secs(id: i32, group: Option<i32>) -> f64 {
    fired_effects(id, group)
        .iter()
        .filter(|e| e.kind == effect::RUSHED && e.value > 0)
        .map(scaled)
        .fold(0.0, f64::max)
}

/// Share of max HP that the skill's negative recovery effects remove.
pub fn hp_drain_ratio(id: i32, group: Option<i32>) -> f64 {
    fired_effects(id, group)
        .iter()
        .filter(|e| e.kind == effect::RECOVERY && e.value < 0)
        .map(|e| scaled(e).abs())
        .sum()
}

fn recovery_ratio(id: i32, group: Option<i32>) -> f64 {
    fired_effects(id, group)
        .iter()
        .filter(|e| e.kind == effect::RECOVERY && e.value > 0)
        .map(scaled)
        .sum()
}

pub fn base_time(id: i32, group: Option<i32>) -> i32 {
    fired_group(id, group).map_or(0, |g| g.base_time)
}

/// Effect duration in seconds. Skills firing at the start use the base time;
/// later ones report their duration in the replay. Two seconds otherwise.
pub fn duration(
    id: i32,
    course_distance: f64,
    time: f64,
    reported: Option<i32>,
    group: Option<i32>,
) -> f64 {
    if time.abs() > 1e-9 {
        return reported.filter(|&d| d > 0).map_or(2.0, |d| f64::from(d) / 10000.0);
    }
    match base_time(id, group) {
        base if base > 0 => f64::from(base) / 10000.0 * (course_distance / 1000.0),
        _ => 2.0,
    }
}

pub fn event_duration(event: &SimEvent, course_distance: f64) -> f64 {
    duration(
        event.skill_id(),
        course_distance,
        event.time,
        event.duration_param(),
        event.group(),
    )
}

// ---------------------------------------------------------------------------
// Skill points

/// Skills that have to be bought to own `learned`, itself first.
fn purchases(learned: i32) -> Vec<i32> {
    let skills = &Database::global().skills;
    let id = match skills.get(&learned) {
        Some(s) if s.evolution_base_skill_id != 0 => s.evolution_base_skill_id,
        _ => learned,
    };
    let mut out = vec![id];
    let Some(skill) = skills.get(&id).filter(|s| matches!(s.rarity, 1 | 2)) else {
        return out;
    };
    let family = id / 10 * 10;
    let mut prerequisites: Vec<&Skill> = (family + 1..family + 10)
        .filter_map(|id| skills.get(&id))
        .filter(|c| c.rarity == 1 && c.grade_value > 0)
        .filter(|c| skill.rarity == 2 || c.grade_value < skill.grade_value)
        .collect();
    prerequisites.sort_by_key(|s| std::cmp::Reverse(s.grade_value));
    out.extend(prerequisites.iter().map(|s| s.id));
    out
}

fn cost(id: i32) -> i32 {
    Database::global().skill_need_points.get(&id).copied().unwrap_or(0)
}

/// Costs of a skill and its prerequisites, without the free ones.
pub fn point_cost(learned: i32) -> Vec<i32> {
    purchases(learned).into_iter().map(cost).filter(|&c| c > 0).collect()
}

pub fn total_points(skills: &[CharaSkill]) -> i32 {
    let bought: BTreeSet<i32> = skills.iter().flat_map(|s| purchases(s.id)).collect();
    bought.into_iter().map(cost).sum()
}

// ---------------------------------------------------------------------------
// Skills that cost their user HP

const RANDOM_SELF_DRAIN: [i32; 2] = [202_031, 202_032];
const FIXED_SELF_DRAIN: [i32; 8] =
    [100_711, 900_711, 202_151, 202_152, 202_391, 202_392, 202_421, 210_101];

fn fixed_self_drain(id: i32, group: Option<i32>) -> f64 {
    if FIXED_SELF_DRAIN.contains(&id) { hp_drain_ratio(id, group) } else { 0.0 }
}

struct DrainEstimator<'a> {
    sim: &'a RaceSim,
    horses: &'a [Horse],
    runner: usize,
    max_hp: f64,
}

impl DrainEstimator<'_> {
    /// Known instant HP loss in `(start, end]`, not counting `ignored`.
    fn known_loss(&self, start: f64, end: f64, ignored: Option<&SimEvent>) -> f64 {
        let events = self.sim.events.iter().filter(|e| e.time > start && e.time <= end);
        events
            .filter(|e| e.is_skill())
            .map(|event| {
                let (id, group) = (event.skill_id(), event.group());
                let mut loss = 0.0;
                if event.runner() == self.runner {
                    loss -= self.max_hp * recovery_ratio(id, group);
                    if !ignored.is_some_and(|i| std::ptr::eq(i, event)) {
                        loss += self.max_hp * fixed_self_drain(id, group);
                    }
                }
                if targeting(self.sim, self.horses, event, self.runner).is_hit() {
                    loss += self.max_hp * hp_drain_ratio(id, group);
                }
                loss
            })
            .sum()
    }

    fn observed_loss(&self, frame: usize) -> Option<f64> {
        let (now, next) =
            (self.sim.horse(frame, self.runner)?, self.sim.horse(frame + 1, self.runner)?);
        Some(f64::from(now.hp - next.hp))
    }

    /// Ordinary HP use per second between `frame` and the next one.
    fn rate(&self, frame: usize) -> Option<f64> {
        let (start, end) = (self.sim.frames[frame].time, self.sim.frames.get(frame + 1)?.time);
        if end <= start {
            return None;
        }
        let loss = self.observed_loss(frame)? - self.known_loss(start, end, None);
        Some(loss.max(0.0) / (end - start))
    }
}

/// The gambling skills cost 0%, 2% or 4% of max HP; pick the outcome that best
/// explains the HP lost in the frame interval around the activation.
fn random_self_drain(sim: &RaceSim, horses: &[Horse], event: &SimEvent) -> Option<f64> {
    let runner = event.runner();
    let end = sim.frames.iter().position(|f| f.time >= event.time)?;
    if end < 2 || end + 1 >= sim.frames.len() {
        return None;
    }
    let start = end - 1;
    let max_hp = f64::from(sim.start_hp(runner)?);
    let (from, to) = (sim.frames[start].time, sim.frames[end].time);
    if max_hp <= 0.0 || to <= from {
        return None;
    }
    let estimator = DrainEstimator { sim, horses, runner, max_hp };
    let usual = (estimator.rate(start - 1)? + estimator.rate(end)?) / 2.0 * (to - from);
    let drained = estimator.observed_loss(start)?
        - usual
        - estimator.known_loss(from, to, Some(event));
    let ratio = drained / max_hp;
    [0.0, 0.02, 0.04]
        .into_iter()
        .min_by(|a, b| (a - ratio).abs().total_cmp(&(b - ratio).abs()))
}

/// Share of max HP a skill cost its own user, for skills that do so.
pub fn self_drain_ratio(sim: &RaceSim, horses: &[Horse], event: &SimEvent) -> Option<f64> {
    let id = event.skill_id();
    if RANDOM_SELF_DRAIN.contains(&id) {
        random_self_drain(sim, horses, event)
    } else if FIXED_SELF_DRAIN.contains(&id) {
        Some(fixed_self_drain(id, event.group()))
    } else {
        None
    }
}

// ---------------------------------------------------------------------------

/// Last activation's condition group for each skill a runner used.
pub fn activated_groups(sim: &RaceSim, runner: usize) -> HashMap<i32, Option<i32>> {
    sim.skills_of(runner).map(|e| (e.skill_id(), e.group())).collect()
}

/// Sum of the stat passives a runner activated.
pub fn activated_passives(sim: &RaceSim, runner: usize) -> Stats {
    // Sum in activation order so that results do not depend on hashing.
    let groups = activated_groups(sim, runner);
    let mut seen = BTreeSet::new();
    let mut stats = Stats::default();
    for id in sim.skills_of(runner).map(SimEvent::skill_id) {
        if seen.insert(id) {
            stats.add(passive_stats(id, groups[&id]));
        }
    }
    stats
}
