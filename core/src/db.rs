//! Reader for `umdb.binarypb.gz` (schema: hakuraku `umdb/data.proto`).

use std::collections::HashMap;
use std::io::Read;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkillEffect {
    pub kind: i32,
    pub value: i32,
}

#[derive(Debug, Clone, Default)]
pub struct ConditionGroup {
    pub condition: String,
    pub base_time: i32,
    pub effects: Vec<SkillEffect>,
}

#[derive(Debug, Clone, Default)]
pub struct Skill {
    pub id: i32,
    pub name: Option<String>,
    pub grade_value: i32,
    pub rarity: i32,
    pub groups: Vec<ConditionGroup>,
    pub icon_id: i32,
    pub activate_lot: i32,
    pub evolution_base_skill_id: i32,
}

#[derive(Debug, Clone, Default)]
pub struct RaceInstance {
    pub id: i32,
    pub name: String,
    pub distance: i32,
    pub course_set_id: i32,
}

#[derive(Debug, Default)]
pub struct Database {
    pub version: String,
    pub charas: HashMap<i32, String>,
    chara_order: Vec<i32>,
    pub cards: HashMap<i32, String>,
    pub support_cards: HashMap<i32, String>,
    pub race_instances: HashMap<i32, RaceInstance>,
    pub skills: HashMap<i32, Skill>,
    pub skill_need_points: HashMap<i32, i32>,
    /// `(id, min_value)`, highest first.
    pub ranks: Vec<(i32, i32)>,
    text: HashMap<(i32, i32), String>,
}

struct Wire<'a>(&'a [u8]);

enum Value<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Fixed,
}

impl Value<'_> {
    fn int(&self) -> i32 {
        match self {
            Value::Varint(v) => *v as i64 as i32,
            _ => 0,
        }
    }
    fn zigzag(&self) -> i32 {
        match self {
            Value::Varint(v) => ((*v >> 1) as i64 ^ -((*v & 1) as i64)) as i32,
            _ => 0,
        }
    }
    fn string(&self) -> String {
        String::from_utf8_lossy(self.bytes()).into_owned()
    }
}

impl<'a> Value<'a> {
    fn bytes(&self) -> &'a [u8] {
        match self {
            Value::Bytes(b) => b,
            _ => &[],
        }
    }
}

impl<'a> Wire<'a> {
    fn varint(&mut self) -> Option<u64> {
        let mut out = 0u64;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = self.0.split_first()?;
            self.0 = rest;
            out |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(out);
            }
        }
        None
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        if len > self.0.len() {
            return None;
        }
        let (head, rest) = self.0.split_at(len);
        self.0 = rest;
        Some(head)
    }
}

impl<'a> Iterator for Wire<'a> {
    type Item = (u32, Value<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        if self.0.is_empty() {
            return None;
        }
        let key = self.varint()?;
        let value = match key & 7 {
            0 => Value::Varint(self.varint()?),
            1 => {
                self.take(8)?;
                Value::Fixed
            }
            2 => {
                let len = self.varint()? as usize;
                Value::Bytes(self.take(len)?)
            }
            5 => {
                self.take(4)?;
                Value::Fixed
            }
            _ => return None,
        };
        Some(((key >> 3) as u32, value))
    }
}

fn id_and_name(bytes: &[u8]) -> (i32, String) {
    let mut out = (0, String::new());
    for (field, value) in Wire(bytes) {
        match field {
            1 => out.0 = value.int(),
            2 => out.1 = value.string(),
            _ => {}
        }
    }
    out
}

fn parse_group(bytes: &[u8]) -> ConditionGroup {
    let mut group = ConditionGroup::default();
    for (field, value) in Wire(bytes) {
        match field {
            1 => group.condition = value.string(),
            2 => group.base_time = value.int(),
            3 => {
                let mut effect = SkillEffect { kind: 0, value: 0 };
                for (field, value) in Wire(value.bytes()) {
                    match field {
                        1 => effect.kind = value.int(),
                        2 => effect.value = value.int(),
                        _ => {}
                    }
                }
                group.effects.push(effect);
            }
            _ => {}
        }
    }
    group
}

fn parse_skill(bytes: &[u8]) -> Skill {
    let mut skill = Skill::default();
    for (field, value) in Wire(bytes) {
        match field {
            1 => skill.id = value.int(),
            2 => skill.name = Some(value.string()),
            3 => skill.grade_value = value.zigzag(),
            5 => skill.rarity = value.int(),
            6 => skill.groups.push(parse_group(value.bytes())),
            7 => skill.icon_id = value.int(),
            8 => skill.activate_lot = value.int(),
            9 => skill.evolution_base_skill_id = value.int(),
            _ => {}
        }
    }
    skill
}

/// Decompresses one of the embedded `.gz` files.
pub(crate) fn gunzip(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .read_to_end(&mut out)
        .expect("embedded data is valid gzip");
    out
}

impl Database {
    pub fn parse(bytes: &[u8]) -> Self {
        let mut db = Database::default();
        for (field, value) in Wire(bytes) {
            let body = value.bytes();
            match field {
                1 => db.version = value.string(),
                2 => {
                    let (id, name) = id_and_name(body);
                    db.chara_order.push(id);
                    db.charas.insert(id, name);
                }
                4 => {
                    let mut race = RaceInstance::default();
                    for (field, value) in Wire(body) {
                        match field {
                            1 => race.id = value.int(),
                            2 => race.name = value.string(),
                            3 => race.distance = value.int(),
                            5 => race.course_set_id = value.int(),
                            _ => {}
                        }
                    }
                    db.race_instances.insert(race.id, race);
                }
                7 => {
                    let skill = parse_skill(body);
                    db.skills.insert(skill.id, skill);
                }
                9 => {
                    let (id, name) = id_and_name(body);
                    db.cards.insert(id, name);
                }
                11 => {
                    let (id, name) = id_and_name(body);
                    db.support_cards.insert(id, name);
                }
                12 => {
                    let (mut category, mut index, mut text) = (0, 0, String::new());
                    for (field, value) in Wire(body) {
                        match field {
                            2 => category = value.int(),
                            3 => index = value.int(),
                            4 => text = value.string(),
                            _ => {}
                        }
                    }
                    db.text.insert((category, index), text);
                }
                13 => {
                    let (mut id, mut points) = (0, 0);
                    for (field, value) in Wire(body) {
                        match field {
                            1 => id = value.int(),
                            2 => points = value.int(),
                            _ => {}
                        }
                    }
                    db.skill_need_points.insert(id, points);
                }
                14 => {
                    let (mut id, mut min) = (0, 0);
                    for (field, value) in Wire(body) {
                        match field {
                            1 => id = value.int(),
                            2 => min = value.int(),
                            _ => {}
                        }
                    }
                    db.ranks.push((id, min));
                }
                _ => {}
            }
        }
        db.ranks.sort_by_key(|&(_, min)| std::cmp::Reverse(min));
        // The original looks characters up in ascending id order.
        db.chara_order.sort_unstable();
        db
    }

    pub fn global() -> &'static Database {
        static DB: OnceLock<Database> = OnceLock::new();
        DB.get_or_init(|| {
            Database::parse(&gunzip(include_bytes!("../data/umdb.binarypb.gz")))
        })
    }

    pub fn text(&self, category: i32, index: i32) -> Option<&str> {
        self.text.get(&(category, index)).map(String::as_str)
    }

    pub fn skill_name(&self, id: i32) -> String {
        if let Some(name) = self.skills.get(&id).and_then(|s| s.name.as_deref()) {
            return name.to_owned();
        }
        crate::gamedata::GameData::global()
            .skill_names
            .get(&id)
            .cloned()
            .unwrap_or_else(|| format!("Unknown Skill {id}"))
    }

    pub fn has_activate_lot(&self, id: i32) -> bool {
        self.skills.get(&id).is_some_and(|s| s.activate_lot == 1)
    }

    /// Looks a character up by name, ignoring case, spaces and punctuation.
    pub fn chara_id_by_name(&self, name: &str) -> Option<i32> {
        fn normalize(name: &str) -> String {
            name.trim()
                .to_lowercase()
                .chars()
                .filter(|c| !c.is_whitespace() && !matches!(c, '\'' | '’' | '.' | '_' | '-'))
                .collect()
        }
        let wanted = normalize(name);
        if wanted.is_empty() {
            return None;
        }
        self.chara_order
            .iter()
            .copied()
            .find(|id| normalize(&self.charas[id]) == wanted)
    }

    /// Rank id (1 = G, 2 = G+, …) for a rating.
    pub fn rank_id(&self, score: f64) -> i32 {
        self.ranks
            .iter()
            .find(|&&(_, min)| score >= f64::from(min))
            .or(self.ranks.last())
            .map_or(1, |&(id, _)| id)
    }
}
