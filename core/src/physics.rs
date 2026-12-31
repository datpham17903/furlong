//! Race formulas: target speed, stat adjustment and HP consumption.

use crate::gamedata::GameData;

pub const STAT_CAP: f64 = 1200.0;
pub const SLOPE_SCALE: f64 = 10000.0;
pub const SLOPE_PENALTY: f64 = 200.0;
pub const DOWNHILL_BONUS_BASE: f64 = 0.3;
pub const DOWNHILL_BONUS_DIVISOR: f64 = 100_000.0;
/// Actual / reference HP use below this means downhill mode is likely.
pub const DOWNHILL_HP_RATIO: f64 = 0.8;
pub const DOWNHILL_HP_RATIO_STRONG: f64 = 0.5;
pub const DOWNHILL_HP_RATIO_PACE_DOWN: f64 = 0.3;
pub const PACE_UP: f64 = 1.04;
pub const OVERTAKE: f64 = 1.05;
pub const PACE_DOWN: f64 = 0.915;
const RUSH_BOOST: f64 = 1.04;
pub const RUNAWAY_SKILL: i32 = 202051;
/// Flat bonus to every stat in career races.
pub const CAREER_STAT_BONUS: f64 = 400.0;
/// Scale from replay time to simulator time for mode durations.
pub const MODE_TIME_SCALE: f64 = 15.0 / 16.0;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Stats {
    pub speed: f64,
    pub stamina: f64,
    pub power: f64,
    pub guts: f64,
    pub wisdom: f64,
}

impl Stats {
    pub fn all(value: f64) -> Self {
        Stats { speed: value, stamina: value, power: value, guts: value, wisdom: value }
    }
    pub fn add(&mut self, other: Stats) {
        self.speed += other.speed;
        self.stamina += other.stamina;
        self.power += other.power;
        self.guts += other.guts;
        self.wisdom += other.wisdom;
    }
    pub fn highest(&self) -> f64 {
        self.speed.max(self.stamina).max(self.power).max(self.guts).max(self.wisdom)
    }
}

/// Mood runs from 1 (Awful) to 5 (Great).
pub fn mood_modifier(mood: i32) -> f64 {
    match mood {
        5 => 1.04,
        4 => 1.02,
        2 => 0.98,
        1 => 0.96,
        _ => 1.0,
    }
}

fn strategy_coeffs(strategy: i32, runaway: bool) -> [f64; 3] {
    if runaway {
        return [1.063, 0.962, 0.95];
    }
    match strategy {
        2 => [0.978, 0.991, 0.975],
        3 => [0.938, 0.998, 0.994],
        4 => [0.931, 1.0, 1.0],
        _ => [1.0, 0.98, 0.962],
    }
}

fn distance_proficiency(aptitude: i32) -> f64 {
    match aptitude {
        8 => 1.05,
        6 => 0.9,
        5 => 0.8,
        4 => 0.6,
        3 => 0.4,
        2 => 0.2,
        1 => 0.1,
        _ => 1.0,
    }
}

pub fn strategy_proficiency(aptitude: i32) -> f64 {
    match aptitude {
        8 => 1.1,
        6 => 0.85,
        5 => 0.75,
        4 => 0.6,
        3 => 0.4,
        2 => 0.2,
        1 => 0.1,
        _ => 1.0,
    }
}

/// 1 = Sprint, 2 = Mile, 3 = Medium, 4 = Long.
pub fn distance_category(distance: f64) -> usize {
    match distance {
        d if d <= 1400.0 => 1,
        d if d <= 1800.0 => 2,
        d if d <= 2400.0 => 3,
        _ => 4,
    }
}

pub fn ground_power_bonus(surface: i32, condition: i32) -> f64 {
    match surface {
        2 if condition == 2 => -50.0,
        2 => -100.0,
        1 if condition == 1 => 0.0,
        1 => -50.0,
        _ => 0.0,
    }
}

pub fn ground_speed_bonus(condition: i32) -> f64 {
    if condition == 4 { -50.0 } else { 0.0 }
}

pub fn ground_hp_modifier(surface: i32, condition: i32) -> f64 {
    match (surface, condition) {
        (1, 3 | 4) | (2, 4) => 1.02,
        (2, 3) => 1.01,
        _ => 1.0,
    }
}

pub fn adjust_stat(stat: f64, mood: i32, bonus: f64) -> f64 {
    let capped = if stat > STAT_CAP { STAT_CAP + (stat - STAT_CAP) / 2.0 } else { stat };
    capped * mood_modifier(mood) + bonus
}

pub fn base_speed(course_distance: f64) -> f64 {
    20.0 - (course_distance - 2000.0) / 1000.0
}

/// HP per second at `speed`, before guts and ground modifiers.
pub fn reference_hp_use(speed: f64, course_distance: f64) -> f64 {
    let excess = (speed - base_speed(course_distance) + 12.0).max(0.0);
    20.0 * excess.powi(2) / 144.0
}

/// HP per second multiplier in the late race.
pub fn guts_hp_modifier(guts: f64) -> f64 {
    1.0 + 200.0 / (600.0 * guts).sqrt()
}

pub fn uphill_penalty(slope: f64, power: f64) -> f64 {
    slope / SLOPE_SCALE * SLOPE_PENALTY / power
}

pub fn downhill_bonus(slope: f64) -> f64 {
    DOWNHILL_BONUS_BASE + slope.abs() / DOWNHILL_BONUS_DIVISOR
}

pub fn spot_struggle_bonus(guts: f64) -> f64 {
    (500.0 * guts).powf(0.6) * 0.0001
}

pub fn dueling_bonus(guts: f64) -> f64 {
    (200.0 * guts).powf(0.708) * 0.0001
}

/// HP needed at 2/3 of the course for a full last spurt.
pub fn required_spurt_hp(
    course_distance: f64,
    spurt_speed: f64,
    guts: f64,
    ground_modifier: f64,
) -> Option<f64> {
    if !(spurt_speed > 0.0 && guts > 0.0) {
        return None;
    }
    let excess = spurt_speed - base_speed(course_distance) + 12.0;
    let drain = 20.0 * excess.powi(2) / 144.0 * ground_modifier * guts_hp_modifier(guts);
    Some((course_distance / 3.0 - 62.0) / spurt_speed * drain)
}

/// Bonus to speed from meeting the course's stat thresholds.
fn track_stat_modifier(course: Option<i32>, stats: &Stats, mood: i32) -> f64 {
    let thresholds = course.and_then(|id| GameData::global().stat_thresholds.get(&id));
    let Some(names) = thresholds.filter(|names| !names.is_empty()) else {
        return 1.0;
    };
    let total: f64 = names
        .iter()
        .map(|name| {
            let stat = match name.as_str() {
                "speed" => stats.speed,
                "stamina" => stats.stamina,
                "power" => stats.power,
                "guts" => stats.guts,
                "wisdom" => stats.wisdom,
                _ => 0.0,
            };
            match stat * mood_modifier(mood) {
                v if v > 900.0 => 1.2,
                v if v > 600.0 => 1.15,
                v if v > 300.0 => 1.1,
                _ => 1.05,
            }
        })
        .sum();
    total / names.len() as f64
}

#[derive(Debug, Clone, Copy)]
pub struct SpeedInput {
    pub course_distance: f64,
    pub course: Option<i32>,
    pub distance: f64,
    pub stats: Stats,
    pub strategy: i32,
    pub distance_aptitude: i32,
    pub strategy_aptitude: i32,
    pub mood: i32,
    pub runaway: bool,
    pub last_spurt: bool,
    pub slope: f64,
    /// Flat stat bonuses from passives and the ground.
    pub bonus: Stats,
    pub speed_buff: f64,
    pub spot_struggle: bool,
    pub dueling: bool,
    /// The "speed up" variant of being rushed.
    pub rush_boost: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetSpeed {
    pub min: f64,
    pub max: f64,
    pub base: f64,
}

struct SpeedTerms {
    base: f64,
    coeffs: [f64; 3],
    speed: f64,
    guts_stat: f64,
}

impl SpeedInput {
    fn terms(&self) -> SpeedTerms {
        let speed_stat = adjust_stat(self.stats.speed, self.mood, 0.0)
            * track_stat_modifier(self.course, &self.stats, self.mood)
            + self.bonus.speed;
        SpeedTerms {
            base: base_speed(self.course_distance),
            coeffs: strategy_coeffs(self.strategy, self.runaway),
            speed: (500.0 * speed_stat).sqrt()
                * distance_proficiency(self.distance_aptitude)
                * 0.002,
            guts_stat: adjust_stat(self.stats.guts, self.mood, self.bonus.guts),
        }
    }

    /// Everything applied after the phase speed.
    fn finish(&self, mut speed: f64, guts: f64, mode: f64) -> f64 {
        if self.slope > 0.0 {
            let power = adjust_stat(self.stats.power, self.mood, self.bonus.power);
            speed -= uphill_penalty(self.slope, power);
        }
        speed *= mode;
        if self.rush_boost {
            speed *= RUSH_BOOST;
        }
        speed += self.speed_buff;
        if self.spot_struggle {
            speed += spot_struggle_bonus(guts);
        }
        if self.dueling {
            speed += dueling_bonus(guts);
        }
        speed
    }

    pub fn target_speed(&self) -> TargetSpeed {
        self.target_speed_in_mode(1.0)
    }

    /// With the multiplier of a position-keep mode, such as [`PACE_UP`].
    pub fn target_speed_in_mode(&self, multiplier: f64) -> TargetSpeed {
        let terms = self.terms();
        let phase = if self.distance >= self.course_distance * 2.0 / 3.0 {
            2
        } else if self.distance >= self.course_distance / 6.0 {
            1
        } else {
            0
        };
        let mut target = terms.base * terms.coeffs[phase];
        if phase == 2 {
            target += terms.speed;
        }
        if self.last_spurt {
            let late = terms.base * terms.coeffs[2] + terms.speed;
            target = self.spurt_speed(&terms, late);
        }
        let base = self.finish(target, terms.guts_stat, multiplier);
        if self.last_spurt {
            return TargetSpeed { min: base, max: base, base };
        }
        let wisdom = adjust_stat(self.stats.wisdom, self.mood, 0.0)
            * strategy_proficiency(self.strategy_aptitude)
            + self.bonus.wisdom;
        let max = wisdom / 5500.0 * (wisdom * 0.1).log10();
        let min = max - 0.65;
        TargetSpeed {
            min: base + terms.base * (min / 100.0),
            max: base + terms.base * (max / 100.0),
            base,
        }
    }

    fn spurt_speed(&self, terms: &SpeedTerms, late_base: f64) -> f64 {
        let guts = (450.0 * terms.guts_stat).powf(0.597) * 0.0001;
        (late_base + 0.01 * terms.base) * 1.05 + terms.speed + guts
    }

    /// Last-spurt speed if the late-race base speed is first truncated to two
    /// decimals.
    pub fn spurt_speed_truncated(&self) -> f64 {
        let terms = self.terms();
        let late = terms.base * terms.coeffs[2] + terms.speed;
        let late = (late * 100.0).floor() / 100.0;
        self.finish(self.spurt_speed(&terms, late), terms.guts_stat, 1.0)
    }
}

/// Speed offset, as `(m/s, percent)`, that a section's wit roll produced.
pub fn section_wit_roll(
    course_distance: f64,
    wisdom: f64,
    strategy_aptitude: i32,
    mood: i32,
    wisdom_bonus: f64,
    roll: f64,
) -> (f64, f64) {
    let adjusted =
        adjust_stat(wisdom, mood, 0.0) * strategy_proficiency(strategy_aptitude) + wisdom_bonus;
    let max = adjusted / 5500.0 * (0.1 * adjusted).log10();
    let percent = max - 0.65 + roll * 0.65;
    (base_speed(course_distance) * percent / 100.0, percent)
}

/// Distance range behind the leader that position keeping aims for.
pub fn position_keep_range(strategy: i32, course_distance: f64) -> Option<(f64, f64)> {
    let factor = 1.0 + (course_distance - 1000.0) * 0.0008;
    match strategy {
        1 => Some((0.0, 3.0)),
        2 => Some((3.0, 5.0 * factor)),
        3 => Some((6.5 * factor, 7.0 * factor)),
        4 => Some((7.5 * factor, 8.0 * factor)),
        _ => None,
    }
}
