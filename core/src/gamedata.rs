//! Course data and other tables from hakuraku's `gamedata.bin.gz`.

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Corner {
    pub start: f64,
    pub length: f64,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Straight {
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
pub struct Slope {
    pub start: f64,
    pub length: f64,
    pub slope: f64,
}

impl Slope {
    pub fn contains(&self, distance: f64) -> bool {
        distance >= self.start && distance < self.start + self.length
    }
    pub fn end(&self) -> f64 {
        self.start + self.length
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Course {
    #[serde(default)]
    pub race_track_id: i32,
    pub distance: f64,
    #[serde(default)]
    pub surface: i32,
    #[serde(default)]
    pub turn: i32,
    #[serde(default)]
    pub course: i32,
    #[serde(default)]
    pub lane_max: f64,
    #[serde(default)]
    pub corners: Vec<Corner>,
    #[serde(default)]
    pub straights: Vec<Straight>,
    #[serde(default)]
    pub slopes: Vec<Slope>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Cup {
    pub name: String,
    pub track: String,
    pub surface: i32,
    pub distance: f64,
    /// `YYYY-MM-DD`
    pub date: String,
}

#[derive(Debug, Clone)]
pub struct CourseShape {
    pub distance: f64,
    pub points: Vec<[f64; 2]>,
}

#[derive(Debug, Default)]
pub struct GameData {
    pub skill_names: HashMap<i32, String>,
    pub courses: BTreeMap<i32, Course>,
    pub cups: Vec<Cup>,
    pub track_names: BTreeMap<i32, String>,
    pub stat_thresholds: HashMap<i32, Vec<String>>,
    pub shapes: HashMap<i32, CourseShape>,
    pub base_ratios: HashMap<i32, f64>,
}

fn entries(value: &Value) -> impl Iterator<Item = (i32, &Value)> {
    value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| Some((key.parse().ok()?, value)))
}

impl GameData {
    fn parse(root: &Value) -> Self {
        let mut data = GameData::default();
        for skill in root["skills"].as_array().into_iter().flatten() {
            if let (Some(id), Some(name)) = (skill["id"].as_i64(), skill["enname"].as_str()) {
                data.skill_names.insert(id as i32, name.to_owned());
            }
        }
        for (id, course) in entries(&root["tracks/course_data"]) {
            if let Ok(course) = Course::deserialize(course) {
                data.courses.insert(id, course);
            }
        }
        data.cups = Vec::deserialize(&root["tracks/cups"]["cups"]).unwrap_or_default();
        for (id, names) in entries(&root["tracks/tracknames"]) {
            if let Some(name) = names[1].as_str() {
                data.track_names.insert(id, name.to_owned());
            }
        }
        let filters = &root["tracks/racetracks"]["pageProps"]["racetrackFilterData"];
        for track in filters.as_array().into_iter().flatten() {
            let Some(id) = track["id"].as_i64() else { continue };
            let stats = Vec::deserialize(&track["statThresholds"]).unwrap_or_default();
            data.stat_thresholds.entry(id as i32).or_insert(stats);
        }
        for (id, shape) in entries(&root["tracks/course_shapes"]) {
            let points = Vec::deserialize(&shape["points"]).unwrap_or_default();
            if let Some(distance) = shape["distance"].as_f64() {
                data.shapes.insert(id, CourseShape { distance, points });
            }
        }
        for (id, ratio) in entries(&root["tracks/course_base_ratios"]) {
            if let Some(ratio) = ratio.as_f64() {
                data.base_ratios.insert(id, ratio);
            }
        }
        data
    }

    pub fn global() -> &'static GameData {
        static DATA: OnceLock<GameData> = OnceLock::new();
        DATA.get_or_init(|| {
            let bytes = crate::db::gunzip(include_bytes!("../data/gamedata.bin.gz"));
            let root = serde_json::from_slice(&bytes).expect("embedded game data is valid JSON");
            GameData::parse(&root)
        })
    }

    pub fn course(&self, id: Option<i32>) -> Option<&Course> {
        self.courses.get(&id?)
    }

    pub fn slopes(&self, course: Option<i32>) -> &[Slope] {
        self.course(course).map_or(&[], |c| &c.slopes)
    }

    pub fn surface(&self, course: Option<i32>) -> i32 {
        self.course(course).map_or(0, |c| c.surface)
    }
}
