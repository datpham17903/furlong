//! Runner and race descriptions extracted from a race file.

use crate::db::Database;
use crate::physics::Stats;
use crate::sim::RaceSim;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharaSkill {
    pub id: i32,
    pub level: i32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SupportCard {
    pub position: i32,
    pub id: i32,
    pub limit_break: i32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Parent {
    /// Tens digit = which parent, ones digit = 0 for the parent, 1–2 for grandparents.
    pub position: i32,
    pub card_id: i32,
    /// `(factor id, level)`
    pub factors: Vec<(i32, i32)>,
}

/// One runner. Aptitudes run from 1 (G) to 8 (S).
#[derive(Debug, Clone, Default)]
pub struct Horse {
    /// Zero-based index into the replay's runner arrays.
    pub index: usize,
    pub name: Option<String>,
    pub trainer: Option<String>,
    pub viewer_id: i64,
    pub team_id: Option<i64>,
    pub chara_id: i32,
    pub card_id: i32,
    pub mood: i32,
    /// 1 = Front, 2 = Pace, 3 = Late, 4 = End.
    pub running_style: i32,
    pub gate: Option<i32>,
    pub popularity: Option<i32>,
    pub stats: Stats,
    pub skills: Vec<CharaSkill>,
    /// Indexed by distance category − 1.
    pub distance_aptitude: [Option<i32>; 4],
    /// Indexed by running style − 1.
    pub style_aptitude: [Option<i32>; 4],
    /// Turf, dirt.
    pub ground_aptitude: [Option<i32>; 2],
    pub rank_score: f64,
    pub fan_count: Option<f64>,
    pub deck: Vec<SupportCard>,
    pub parents: Vec<Parent>,
    pub modified_in_lobby: bool,
}

impl Horse {
    pub fn strategy(&self) -> i32 {
        if self.running_style > 0 { self.running_style } else { 1 }
    }
    pub fn skill_level(&self, id: i32) -> Option<i32> {
        self.skills.iter().rev().find(|s| s.id == id).map(|s| s.level)
    }
    /// Aptitude used for position keeping and wit; A when unknown.
    pub fn strategy_aptitude(&self, runaway: bool) -> i32 {
        let style = if runaway { 1 } else { self.strategy() };
        self.style_aptitude_of(style)
    }
    pub fn style_aptitude_of(&self, style: i32) -> i32 {
        usize::try_from(style - 1)
            .ok()
            .and_then(|i| *self.style_aptitude.get(i)?)
            .unwrap_or(7)
    }
    pub fn distance_aptitude_for(&self, category: usize) -> i32 {
        self.distance_aptitude[category - 1].unwrap_or(1)
    }
    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or("Unknown uma / Mob")
    }
    /// `[trainer]`, or the team when the file has no trainer names.
    pub fn sub_label(&self) -> Option<String> {
        match (&self.trainer, self.team_id) {
            (Some(trainer), _) => Some(format!("[{trainer}]")),
            (None, Some(team)) => Some(format!("[Team {team}]")),
            _ => None,
        }
    }
    pub fn full_name(&self) -> String {
        match self.sub_label() {
            Some(label) => format!("{} {label}", self.display_name()),
            None => self.display_name().to_owned(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackDetails {
    pub condition: Option<i32>,
    pub weather: Option<String>,
    pub season: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Race {
    /// Set for the individual races of a Team Trials file.
    pub label: Option<String>,
    pub team_score: Option<f64>,
    /// Sorted by [`Horse::index`].
    pub horses: Vec<Horse>,
    pub sim: RaceSim,
    pub course_id: Option<i32>,
    pub lane_distance_max: Option<f64>,
    pub random_seed: Option<f64>,
    pub race_type: Option<String>,
    pub details: TrackDetails,
    /// Zero-based index of the player's runner, the first one of a team.
    pub player: Option<usize>,
    /// All runners of the player.
    pub own: Vec<usize>,
    /// horseACT version that wrote the file.
    pub writer_version: Option<String>,
    pub missing_training_data: bool,
}

impl Race {
    pub fn horse(&self, index: usize) -> Option<&Horse> {
        self.horses.iter().find(|h| h.index == index)
    }
    pub fn is_career(&self) -> bool {
        self.race_type.as_deref() == Some("Single")
    }
    pub fn ground_condition(&self) -> i32 {
        self.details.condition.unwrap_or(0)
    }
    /// `#2 Name [trainer]`
    pub fn ranked_name(&self, index: usize) -> String {
        let order = self.sim.results.get(index).map_or(0, |r| r.finish_order + 1);
        // The original only names runners when the file describes all of them.
        match self.horse(index) {
            Some(h) if self.horses.len() == self.sim.results.len() => match &h.trainer {
                Some(trainer) => format!("#{order} {} [{trainer}]", h.display_name()),
                None => format!("#{order} {}", h.display_name()),
            },
            _ => format!("#{order}"),
        }
    }
}

const MAX_STATUS: usize = 2500;

/// Rating points for each stat value.
fn status_points() -> &'static [i32; MAX_STATUS + 1] {
    const TO_1200: [i32; 25] = [
        5, 8, 10, 13, 16, 18, 21, 24, 26, 28, 29, 30, 31, 33, 34, 35, 39, 41, 42, 43, 52, 55, 66,
        68, 68,
    ];
    const TO_2000: [i32; 80] = [
        79, 80, 81, 83, 84, 85, 86, 88, 89, 90, 92, 93, 94, 96, 97, 98, 100, 101, 102, 103, 105,
        106, 107, 109, 110, 111, 113, 114, 115, 117, 118, 119, 121, 122, 123, 124, 126, 127, 128,
        130, 131, 132, 134, 135, 136, 138, 139, 140, 141, 143, 144, 145, 147, 148, 149, 151, 152,
        153, 155, 156, 157, 159, 160, 161, 162, 164, 165, 166, 168, 169, 170, 172, 173, 174, 176,
        177, 178, 179, 181, 182,
    ];
    static TABLE: std::sync::OnceLock<[i32; MAX_STATUS + 1]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = [0; MAX_STATUS + 1];
        let mut raw = 0;
        for (stat, score) in table.iter_mut().enumerate().skip(1) {
            if stat == 1201 {
                raw = 38413;
            } else if stat == 2001 {
                raw = 142_796;
            }
            raw += match stat {
                0..=1200 => TO_1200[stat / 50],
                // The last entry of the original table repeats 182.
                1201..=2000 => *TO_2000.get((stat - 1200) / 10).unwrap_or(&182),
                _ => 183 + (stat as i32 - 2001) / 25,
            };
            *score = (raw + 5) / 10;
        }
        table
    })
}

/// Highest aptitude multiplier (in tenths) among the `field==n` conditions.
fn aptitude_multiplier(condition: &str, field: &str, aptitudes: [i32; 4]) -> Option<i32> {
    condition
        .match_indices(field)
        .filter_map(|(at, _)| {
            let rest = condition[at + field.len()..].trim_start().strip_prefix("==")?;
            let digits: String =
                rest.trim_start().chars().take_while(char::is_ascii_digit).collect();
            let index: usize = digits.parse().ok()?;
            let aptitude = index
                .checked_sub(1)
                .and_then(|i| aptitudes.get(i).copied())
                .unwrap_or(0);
            Some(match aptitude {
                7.. => 11,
                5.. => 9,
                2.. => 8,
                _ => 7,
            })
        })
        .max()
}

/// The in-game rating, computed from stats and skills.
pub fn rank_score(
    stats: &Stats,
    skills: &[CharaSkill],
    distances: [i32; 4],
    styles: [i32; 4],
    rarity: Option<i32>,
) -> f64 {
    let db = Database::global();
    let point = |v: f64| {
        if v.is_finite() { status_points()[v.clamp(0.0, MAX_STATUS as f64) as usize] } else { 0 }
    };
    let mut score = [stats.speed, stats.stamina, stats.power, stats.guts, stats.wisdom]
        .into_iter()
        .map(point)
        .sum::<i32>();
    let (mut unique_level, mut unique_id) = (0, 0);
    for learned in skills {
        let id = learned.id;
        if crate::skills::is_base_unique(id) {
            if learned.level > unique_level {
                (unique_level, unique_id) = (learned.level, id);
            }
            continue;
        }
        let Some(skill) = db.skills.get(&id) else { continue };
        if crate::skills::is_inherited_unique(id) {
            score += skill.grade_value;
            continue;
        }
        let multiplier = |field, aptitudes| {
            skill
                .groups
                .iter()
                .filter_map(|g| aptitude_multiplier(&g.condition, field, aptitudes))
                .max()
                .unwrap_or(10)
        };
        let weighted = skill.grade_value
            * multiplier("distance_type", distances)
            * multiplier("running_style", styles);
        score += (weighted + 50).div_euclid(100);
    }
    let lower_rarity = match rarity {
        Some(1 | 2) => true,
        None | Some(0) => unique_id > 0 && unique_id < 20000,
        _ => false,
    };
    f64::from((score + unique_level * if lower_rarity { 120 } else { 170 }).max(0))
}
