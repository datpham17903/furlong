//! Replays the game's pre-race random draws from the race seed.
//!
//! The position in the random stream is found by matching the recorded start
//! delays bit for bit, so results are exact whenever a match exists.

use std::collections::HashMap;

use crate::db::Database;
use crate::physics::{self, STAT_CAP};
use crate::race::Race;
use crate::skills;

const MBIG: i32 = i32::MAX;
const MAX_BASE_SCAN: usize = 2500;
pub const SECTIONS: usize = 24;

/// 564 Escapades and its inherited version, which re-trigger other skills.
const BYPASS_UNIQUES: [i32; 2] = [110_071, 910_071];

/// .NET's `System.Random`.
struct DotNetRandom {
    seeds: [i32; 56],
    next: usize,
    nextp: usize,
}

impl DotNetRandom {
    fn new(seed: i32) -> Self {
        let mut seeds = [0i32; 56];
        let mut mj = 161_803_398i32.wrapping_sub(seed.checked_abs().unwrap_or(i32::MAX));
        seeds[55] = mj;
        let mut mk = 1i32;
        for i in 1..55 {
            let slot = 21 * i % 55;
            seeds[slot] = mk;
            mk = mj.wrapping_sub(mk);
            if mk < 0 {
                mk = mk.wrapping_add(MBIG);
            }
            mj = seeds[slot];
        }
        for _ in 1..5 {
            for i in 1..56 {
                let value = seeds[i].wrapping_sub(seeds[1 + (i + 30) % 55]);
                seeds[i] = if value < 0 { value.wrapping_add(MBIG) } else { value };
            }
        }
        DotNetRandom { seeds, next: 0, nextp: 21 }
    }

    fn next_double(&mut self) -> f64 {
        let step = |i: usize| if i + 1 >= 56 { 1 } else { i + 1 };
        (self.next, self.nextp) = (step(self.next), step(self.nextp));
        let mut value = self.seeds[self.next].wrapping_sub(self.seeds[self.nextp]);
        if value == MBIG {
            value -= 1;
        }
        if value < 0 {
            value = value.wrapping_add(MBIG);
        }
        self.seeds[self.next] = value;
        f64::from(value) * (1.0 / f64::from(MBIG))
    }
}

fn fround(value: f64) -> f64 {
    f64::from(value as f32)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    WonAndFired,
    WonNotTriggered,
    Failed,
    GuaranteedFired,
    GuaranteedNotTriggered,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkillRoll {
    pub outcome: Outcome,
    /// 0–100; must be below `chance`. `None` for skills that do not roll.
    pub roll: Option<f64>,
    /// Activation chance in percent.
    pub chance: f64,
    pub triggered_by_564: bool,
    /// Lost the roll but was fired by 564 Escapades anyway.
    pub retriggered: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RushedRoll {
    pub wisdom: f64,
    pub roll: f64,
    pub modifier: f64,
    pub threshold: f64,
    /// Section the runner gets rushed in, if at all.
    pub section: Option<i32>,
}

impl RushedRoll {
    pub fn rushed(&self) -> bool {
        self.threshold > self.roll
    }
}

#[derive(Debug, Clone, Default)]
pub struct Lottery {
    /// Position of the start delays in the random stream.
    pub base: usize,
    /// Per runner: skill id → roll. Inherited uniques appear under both ids.
    pub skills: Vec<HashMap<i32, SkillRoll>>,
    /// Per runner: the wit roll (0–1) of each of the 24 sections.
    pub sections: Vec<Vec<f64>>,
    pub rushed: Vec<Option<RushedRoll>>,
}

pub fn effective_wisdom(wisdom: f64, mood: i32) -> f64 {
    let capped = if wisdom <= STAT_CAP { wisdom } else { STAT_CAP + (wisdom - STAT_CAP) / 2.0 };
    (capped * (1.0 + 0.02 * f64::from(mood - 3))).clamp(1.0, 2000.0)
}

/// Percent chance for a skill to pass its wit check.
pub fn activation_chance(wisdom: f64, mood: i32) -> f64 {
    (100.0 - 9000.0 / effective_wisdom(wisdom, mood)).max(20.0)
}

struct Entry {
    index: usize,
    chance: f64,
    /// `(id in the file, id the game rolls with)`
    skills: Vec<(i32, i32)>,
}

/// Change to the start delay from Focus-type skills.
fn delay_ability(id: i32) -> Option<f64> {
    let raw = match id {
        200_431 => 4000.0,
        200_432 => 9000.0,
        200_433 => 15000.0,
        _ => return None,
    };
    Some(fround(raw / 10000.0 - 1.0))
}

fn rolls(id: i32) -> bool {
    Database::global().has_activate_lot(id)
}

fn passes(sample: f64, chance: f64) -> (f64, bool) {
    let roll = fround(100.0 * fround(sample));
    (roll, roll < chance)
}

/// Finds where in the stream the recorded start delays were drawn.
fn find_base(race: &Race, entries: &[Entry], samples: &[f64], lots: usize) -> Option<usize> {
    let delays: Vec<u32> =
        race.sim.results.iter().map(|r| (r.start_delay as f32).to_bits()).collect();
    (lots..=MAX_BASE_SCAN).find(|&base| {
        let mut abilities = vec![0.0; delays.len()];
        let mut lot = base - lots;
        for entry in entries {
            for &(_, id) in entry.skills.iter().filter(|s| rolls(s.1)) {
                if let Some(ability) = delay_ability(id) {
                    if passes(samples[lot], entry.chance).1 {
                        abilities[entry.index] = ability;
                    }
                }
                lot += 1;
            }
        }
        delays.iter().enumerate().all(|(i, &recorded)| {
            let raw = fround(fround(0.1) * fround(samples[base + i]));
            let delay = raw * fround(1.0 + abilities[i]);
            (delay as f32).to_bits() == recorded
        })
    })
}

fn rushed_inputs(race: &Race, index: usize, wisdom: f64) -> (f64, f64) {
    let sim = &race.sim;
    let horse = race.horse(index).expect("caller iterates over known runners");
    let modifier = skills::activated_groups(sim, index)
        .into_iter()
        .map(|(id, group)| skills::rush_chance_modifier(id, group))
        .sum();
    let style = match horse.running_style {
        0 => sim.results[index].running_style,
        5 => 1,
        style => style,
    };
    let career = if race.is_career() { physics::CAREER_STAT_BONUS } else { 0.0 };
    let aptitude = physics::strategy_proficiency(horse.style_aptitude_of(style));
    (wisdom * aptitude + skills::activated_passives(sim, index).wisdom + career, modifier)
}

/// `None` if the file has no seed or the stream could not be matched.
pub fn compute(race: &Race) -> Option<Lottery> {
    let seed = race.random_seed?.trunc();
    let seed = if seed > f64::from(i32::MAX) { seed - 4_294_967_296.0 } else { seed } as i32;
    let sim = &race.sim;
    let count = sim.results.len();
    let entries: Vec<Entry> = race
        .horses
        .iter()
        .map(|horse| {
            let owned = skills::owned_unique(horse.card_id);
            let normalize = |id: i32| {
                let inherited = owned >= 0 && id != owned && (100_000..200_000).contains(&id);
                if inherited { id + 800_000 } else { id }
            };
            Entry {
                index: horse.index,
                chance: activation_chance(horse.stats.wisdom, horse.mood),
                skills: horse.skills.iter().map(|s| (s.id, normalize(s.id))).collect(),
            }
        })
        .collect();
    let lots = entries.iter().flat_map(|e| &e.skills).filter(|s| rolls(s.1)).count();

    let mut rng = DotNetRandom::new(seed);
    let samples: Vec<f64> = (0..MAX_BASE_SCAN + count * (SECTIONS + 3))
        .map(|_| rng.next_double())
        .collect();
    let base = find_base(race, &entries, &samples, lots)?;

    let section_start = base + count;
    let sections = (0..count)
        .map(|i| samples[section_start + SECTIONS * i..][..SECTIONS].to_vec())
        .collect();

    let mut rushed = vec![None; count];
    if entries.len() == count {
        let mut at = section_start + SECTIONS * count;
        for entry in &entries {
            let horse = &race.horses[entry.index];
            let wisdom = effective_wisdom(horse.stats.wisdom, horse.mood);
            let (wisdom, modifier) = rushed_inputs(race, entry.index, wisdom);
            let mut roll = RushedRoll {
                wisdom,
                roll: (samples[at] * 100.0).trunc(),
                modifier,
                threshold: (6.5 / (0.1 * wisdom + 1.0).log10()).powi(2) + modifier,
                section: None,
            };
            at += 1;
            if roll.rushed() {
                roll.section = Some((samples[at] * 8.0) as i32 + 2);
                at += 1;
            }
            rushed[entry.index] = Some(roll);
        }
    }

    // First real activation of each skill. A duration of -1 marks the others.
    let fired = |runner: usize, id: i32| {
        sim.skills_of(runner)
            .filter(move |e| e.skill_id() == id && e.duration_param() != Some(-1))
            .map(|e| e.time)
    };
    let by_564 = |runner: usize, id: i32| {
        if BYPASS_UNIQUES.contains(&id) {
            return false;
        }
        let Some(time) = fired(runner, id).reduce(f64::min) else { return false };
        BYPASS_UNIQUES
            .iter()
            .any(|&bypass| fired(runner, bypass).any(|t| (0.0..=0.5).contains(&(time - t))))
    };
    let mut rolls_by_runner = vec![HashMap::new(); count];
    let mut lot = base - lots;
    for entry in &entries {
        for &(raw, id) in &entry.skills {
            let result = rolls(id).then(|| {
                lot += 1;
                passes(samples[lot - 1], entry.chance)
            });
            let any = |test: &dyn Fn(i32) -> bool| test(id) || test(raw);
            let triggered = any(&|id| fired(entry.index, id).next().is_some());
            let triggered_by_564 = any(&|id| by_564(entry.index, id));
            let won = result.map(|(_, won)| won);
            let roll = SkillRoll {
                outcome: match (won, triggered) {
                    (Some(true), true) => Outcome::WonAndFired,
                    (Some(true), false) => Outcome::WonNotTriggered,
                    (Some(false), _) => Outcome::Failed,
                    (None, true) => Outcome::GuaranteedFired,
                    (None, false) => Outcome::GuaranteedNotTriggered,
                },
                roll: result.map(|(roll, _)| roll),
                chance: entry.chance,
                triggered_by_564,
                retriggered: won == Some(false) && triggered_by_564,
            };
            rolls_by_runner[entry.index].insert(raw, roll);
            rolls_by_runner[entry.index].insert(id, roll);
        }
    }
    Some(Lottery { base, skills: rolls_by_runner, sections, rushed })
}
