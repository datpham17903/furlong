//! Works out which runners a skill activation hit.

use crate::race::Horse;
use crate::sim::{RaceSim, SimEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Targeting {
    Hit,
    Miss,
    /// Too close to call from sampled positions; probably a hit.
    AmbiguousHit,
    AmbiguousMiss,
}

impl Targeting {
    pub fn is_hit(self) -> bool {
        matches!(self, Targeting::Hit | Targeting::AmbiguousHit)
    }
    pub fn is_ambiguous(self) -> bool {
        matches!(self, Targeting::AmbiguousHit | Targeting::AmbiguousMiss)
    }
}

/// Skills that hit every opponent ahead; their recorded target mask is not reliable.
const OPPONENTS_AHEAD: [i32; 4] = [200691, 200692, 110301, 910301];
const AMBIGUOUS_DISTANCE: f64 = 0.2;

fn distance_at(sim: &RaceSim, runner: usize, time: f64) -> Option<f64> {
    let next = sim.frames.iter().skip(1).position(|f| f.time >= time).map(|i| i + 1);
    let Some(next) = next else {
        return sim.horse(sim.frames.len().checked_sub(1)?, runner).map(|h| h.distance);
    };
    let (before, after) = (sim.horse(next - 1, runner)?, sim.horse(next, runner)?);
    let (t1, t2) = (sim.frames[next - 1].time, sim.frames[next].time);
    let ratio = if t2 > t1 { (time - t1) / (t2 - t1) } else { 0.0 };
    Some(before.distance + (after.distance - before.distance) * ratio)
}

fn opponents_ahead(
    sim: &RaceSim,
    horses: &[Horse],
    event: &SimEvent,
    target: usize,
) -> Option<Targeting> {
    let team = |index: usize| {
        horses.iter().find(|h| h.index == index).and_then(|h| h.team_id).unwrap_or(0)
    };
    let caster = event.runner();
    if team(caster) > 0 && team(caster) == team(target) {
        return Some(Targeting::Miss);
    }
    let lead =
        distance_at(sim, target, event.time)? - distance_at(sim, caster, event.time)?;
    Some(match (lead > 0.0, lead.abs() <= AMBIGUOUS_DISTANCE) {
        (true, false) => Targeting::Hit,
        (false, false) => Targeting::Miss,
        (true, true) => Targeting::AmbiguousHit,
        (false, true) => Targeting::AmbiguousMiss,
    })
}

pub fn targeting(sim: &RaceSim, horses: &[Horse], event: &SimEvent, target: usize) -> Targeting {
    if event.runner() == target {
        return Targeting::Miss;
    }
    if OPPONENTS_AHEAD.contains(&event.skill_id()) {
        if let Some(state) = opponents_ahead(sim, horses, event, target) {
            return state;
        }
    }
    let mask = event.params.get(4).copied().unwrap_or(0);
    if target < 32 && mask & (1 << target) != 0 { Targeting::Hit } else { Targeting::Miss }
}

/// Opponents' skill activations that hit `target`.
pub fn skills_targeting<'a>(
    sim: &'a RaceSim,
    horses: &'a [Horse],
    target: usize,
) -> impl Iterator<Item = (&'a SimEvent, Targeting)> {
    sim.events
        .iter()
        .filter(|e| e.is_skill())
        .map(move |e| (e, targeting(sim, horses, e, target)))
}
