//! What happens at one moment of a race. Shared by the replay and the overlay.

use furlong_core::analysis::{Context as RaceContext, Span, DUELING, SPOT_STRUGGLE};
use furlong_core::db::Database;
use furlong_core::race::Race;
use furlong_core::skills::{self, Scaling};
use furlong_core::table::Analysis;
use furlong_core::targeting::skills_targeting;
use furlong_core::{heuristics, physics};

use crate::view::RaceView;

/// Skill labels stay up at least this long.
const MIN_LABEL_SECONDS: f64 = 2.0;
/// A skill that affects a runner.
#[derive(Debug, Clone, PartialEq)]
pub struct SkillLabel {
    pub id: i32,
    pub time: f64,
    /// Length of the effect.
    pub duration: f64,
    pub name: String,
    /// Cast by an opponent.
    pub debuff: bool,
}

impl SkillLabel {
    pub fn visible(&self, time: f64) -> bool {
        time >= self.time && time < self.time + self.duration.max(MIN_LABEL_SECONDS)
    }
}

/// Speed changes from skills: `(start, end, m/s)`.
pub type SpeedEffects = Vec<(f64, f64, f64)>;

/// What the replay and the overlay show per runner, worked out once.
#[derive(Default)]
pub struct Labels {
    pub skills: Vec<Vec<SkillLabel>>,
    pub speed: Vec<SpeedEffects>,
    pub max_lane: f64,
}

/// Passives that depend on the course or the season only clutter the start.
fn is_clutter(name: &str) -> bool {
    const PARTS: [&str; 14] = [
        "standard distance",
        "standarddistance",
        "-handed",
        "savvy",
        "days",
        "conditions",
        "winter runner",
        "summer runner",
        "spring runner",
        "fall runner",
        " racecourse",
        "target in sight",
        "focus",
        "concentration",
    ];
    let name = name.to_lowercase();
    PARTS.iter().any(|part| name.contains(part))
}

fn is_automatic_passive(id: i32) -> bool {
    skills::def(id).is_some_and(|s| {
        s.activate_lot == 0 && !s.groups.is_empty() && s.groups.iter().all(|g| g.base_time < 0)
    })
}

impl Labels {
    pub fn new(race: &Race, analysis: &Analysis) -> Self {
        let sim = &race.sim;
        let runners = sim.results.len();
        let distance = analysis.distance;
        let name = |id| Database::global().skill_name(id);
        let mut out = Labels::default();
        for runner in 0..runners {
            let horse = race.horse(runner);
            let team = analysis.team_stats.get(runner).copied().flatten();
            let scaling = horse.map(|h| Scaling::of(h, sim, team));
            let mut labels = Vec::new();
            let mut speed: SpeedEffects = Vec::new();
            for event in sim.skills_of(runner) {
                let (id, group) = (event.skill_id(), event.group());
                let duration = skills::event_duration(event, distance);
                let level = horse.and_then(|h| h.skill_level(id));
                let bonus = skills::speed_bonus(id, group, level, scaling.as_ref(), None);
                if bonus != 0.0 {
                    speed.push((event.time, event.time + duration, bonus));
                }
                let name = name(id);
                if !is_automatic_passive(id) && !is_clutter(&name) {
                    labels.push(SkillLabel {
                        id,
                        time: event.time,
                        duration,
                        name,
                        debuff: false,
                    });
                }
            }
            for (event, state) in skills_targeting(sim, &race.horses, runner) {
                let (id, group) = (event.skill_id(), event.group());
                if !state.is_hit() || event.runner() == runner {
                    continue;
                }
                let duration = skills::event_duration(event, distance);
                let slowdown = skills::speed_debuff(id, group);
                if slowdown > 0.0 {
                    speed.push((event.time, event.time + duration, -slowdown));
                }
                let name = name(id);
                if skills::is_debuff(id, group) && !is_automatic_passive(id) && !is_clutter(&name) {
                    let rushed = skills::rushed_debuff_secs(id, group);
                    let duration = if rushed > 0.0 { rushed } else { duration };
                    labels.push(SkillLabel {
                        id,
                        time: event.time,
                        duration,
                        name,
                        debuff: true,
                    });
                }
            }
            labels.sort_by(|a, b| a.time.total_cmp(&b.time).then_with(|| a.name.cmp(&b.name)));
            out.skills.push(labels);
            out.speed.push(speed);
        }
        let lanes = sim.frames.iter().flat_map(|f| &f.horses).map(|h| h.lane);
        out.max_lane = f64::from(lanes.max().unwrap_or(0)).max(6000.0);
        out
    }
}

/// One runner at the current moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Runner {
    pub distance: f64,
    pub lane: f64,
    /// m/s
    pub speed: f64,
    pub acceleration: f64,
    pub hp: f64,
    pub rushed: i32,
    pub blocked_by: i32,
}

pub fn runners_at(race: &Race, time: f64) -> Vec<Runner> {
    let frames = &race.sim.frames;
    let Some(last) = frames.len().checked_sub(1) else { return Vec::new() };
    let i = frames.partition_point(|f| f.time <= time).saturating_sub(1);
    let (now, next) = (&frames[i], &frames[(i + 1).min(last)]);
    let step = next.time - now.time;
    let share = if step > 0.0 { ((time - now.time) / step).clamp(0.0, 1.0) } else { 0.0 };
    let mix = |a: f64, b: f64| a + (b - a) * share;
    now.horses
        .iter()
        .zip(&next.horses)
        .map(|(a, b)| {
            let state = if share >= 0.5 { b } else { a };
            let (v1, v2) = (f64::from(a.speed) / 100.0, f64::from(b.speed) / 100.0);
            Runner {
                distance: mix(a.distance, b.distance),
                lane: mix(f64::from(a.lane), f64::from(b.lane)),
                speed: mix(v1, v2),
                acceleration: if step > 0.0 { (v2 - v1) / step } else { 0.0 },
                hp: mix(f64::from(a.hp), f64::from(b.hp)),
                rushed: state.temptation,
                blocked_by: state.block_front,
            }
        })
        .collect()
}

/// Speed the runner is trying to reach right now.
pub fn target_speed(
    view: &RaceView,
    runner: usize,
    r: &Runner,
    time: f64,
) -> Option<physics::TargetSpeed> {
    let horse = view.race.horse(runner)?;
    let analysis = &view.analysis;
    if analysis.distance <= 0.0 {
        return None;
    }
    let context = RaceContext::new(&view.race, analysis.course);
    let runaway = analysis.row(runner).is_some_and(|row| row.runaway);
    let mut bonus = analysis.passives.get(runner).copied().unwrap_or_default();
    bonus.power += physics::ground_power_bonus(context.surface, context.condition);
    let active = |all: &[Vec<Span>], name: &str| {
        let spans = all.get(runner).map_or(&[][..], Vec::as_slice);
        spans.iter().any(|s| s.name == name && s.contains(time))
    };
    let spurt = view.race.sim.results[runner].last_spurt_start;
    let mut input = context.speed_input(horse, runaway, bonus);
    input.distance = r.distance;
    input.last_spurt = spurt > 0.0 && r.distance >= spurt;
    input.slope = context.grade_at(r.distance);
    input.spot_struggle = active(&analysis.race_spans, SPOT_STRUGGLE);
    input.dueling = active(&analysis.race_spans, DUELING);
    input.rush_boost = r.rushed == 4;
    input.speed_buff = view.labels.speed[runner]
        .iter()
        .filter(|(start, end, _)| time >= *start && time < *end)
        .map(|(_, _, speed)| speed)
        .sum();
    let mode = |name| active(&analysis.mode_spans, name);
    let multiplier = if mode(heuristics::PACE_UP) || mode(heuristics::SPEED_UP) {
        physics::PACE_UP
    } else if mode(heuristics::OVERTAKE) {
        physics::OVERTAKE
    } else if mode(heuristics::PACE_DOWN) {
        physics::PACE_DOWN
    } else {
        1.0
    };
    Some(input.target_speed_in_mode(multiplier))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates_between_frames() {
        for (_, text) in crate::testing::golden_races() {
            for view in crate::testing::views(&text) {
                let frames = &view.race.sim.frames;
                let (a, b) = (&frames[3], &frames[4]);
                let middle = runners_at(&view.race, (a.time + b.time) / 2.0);
                assert_eq!(middle.len(), a.horses.len());
                let expected = (a.horses[0].distance + b.horses[0].distance) / 2.0;
                assert!((middle[0].distance - expected).abs() < 1e-6);
                assert_eq!(runners_at(&view.race, 1e9).len(), a.horses.len());
                assert_eq!(runners_at(&view.race, -1.0)[0].distance, frames[0].horses[0].distance);
            }
        }
    }

    #[test]
    fn labels_last_at_least_two_seconds() {
        let label = SkillLabel { id: 1, time: 3.0, duration: 0.5, name: "x".into(), debuff: false };
        assert!(label.visible(3.0) && label.visible(4.9) && !label.visible(5.0));
        assert!(is_clutter("Right-Handed ○") && is_clutter("Kyoto Racecourse ◎"));
        assert!(!is_clutter("Corner Adept ○"));
    }
}
