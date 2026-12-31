//! Race file parsing: horseACT exports, raw API captures, Team Trials files
//! and the old two- or three-line text format.

use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::db::Database;
use crate::gamedata::GameData;
use crate::physics::{distance_category, Stats};
use crate::race::{rank_score, CharaSkill, Horse, Parent, Race, SupportCard, TrackDetails};
use crate::sim::decode_base64;

type Result<T> = std::result::Result<T, String>;

const NO_RUNNERS: &str = "Could not find race uma data in this JSON file.";
const NO_REPLAY: &str = "Could not find replay data in this JSON file.";
const EMPTY: &str = "No valid uma entries found in this JSON file.";

/// First of `keys` that is present and not null.
fn get<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    let object = value.as_object()?;
    keys.iter().find_map(|key| object.get(*key).filter(|v| !v.is_null()))
}

/// Accepts numbers and numeric strings.
fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        _ => None,
    }
    .filter(|n| n.is_finite())
}

fn num(value: &Value, keys: &[&str]) -> Option<f64> {
    get(value, keys).and_then(number)
}

fn int(value: &Value, keys: &[&str]) -> Option<i32> {
    num(value, keys).map(|n| n as i32)
}

fn text(value: &Value, keys: &[&str]) -> Option<String> {
    match get(value, keys)? {
        Value::String(s) => Some(s.trim().to_owned()).filter(|s| !s.is_empty()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn array<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Vec<Value>> {
    get(value, keys)?.as_array()
}

fn parse_text(raw: &str) -> Result<Value> {
    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    let error = match serde_json::from_str(trimmed) {
        Ok(value) => return Ok(value),
        Err(error) => error.to_string(),
    };
    let lines: Vec<&str> = trimmed.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if let [horses, scenario, rest @ ..] = &lines[..] {
        if horses.starts_with('[') && rest.len() <= 1 {
            let horses: Value = serde_json::from_str(horses).map_err(|e| e.to_string())?;
            let mut out = match rest.first().map(|meta| serde_json::from_str(meta)) {
                Some(Ok(Value::Object(meta))) => meta,
                _ => Map::new(),
            };
            out.insert("race_horse_data_array".into(), horses);
            out.insert("race_scenario".into(), Value::String((*scenario).to_owned()));
            return Ok(Value::Object(out));
        }
    }
    Err(error)
}

/// Unwraps packet captures so that the race fields are at the top level.
fn normalize(json: Value) -> Value {
    if json["schema"] == "room_match_race_raw/v1" && json["race"].is_object() {
        let room = &json["room_info"];
        let mut race = json["race"].as_object().cloned().unwrap_or_default();
        for (key, fallback) in [("race_instance_id", Value::Null), ("race_type", 8.into())] {
            if race.get(key).is_none_or(Value::is_null) {
                let value = get(room, &[key]).cloned().unwrap_or(fallback);
                race.insert(key.into(), value);
            }
        }
        return Value::Object(race);
    }
    let packet = &json["data"];
    if array(packet, &["race_horse_data_array", "raceHorseDataArray"]).is_none() {
        return json;
    }
    let mut out = packet.as_object().cloned().unwrap_or_default();
    let room = &packet["room_info"];
    for (snake, camel) in [
        ("race_scenario", "raceScenario"),
        ("race_type", "raceType"),
        ("ground_condition", "groundCondition"),
        ("weather", "weather"),
        ("season", "season"),
        ("race_instance_id", "raceInstanceId"),
        ("random_seed", "randomSeed"),
    ] {
        let keys = [snake, camel];
        let value = get(packet, &keys).or_else(|| get(room, &keys));
        if let Some(value) = value.or_else(|| get(&json, &keys)) {
            out.insert(snake.into(), value.clone());
        }
    }
    if let (None, Some(version)) = (out.get("horseACT_version"), json.get("horseACT_version")) {
        out.insert("horseACT_version".into(), version.clone());
    }
    Value::Object(out)
}

fn skills(value: &Value) -> Vec<CharaSkill> {
    let list = value.as_array().into_iter().flatten();
    list.filter_map(|skill| {
        if let Some(id) = skill.as_i64() {
            return Some(CharaSkill { id: id as i32, level: 1 });
        }
        let id = int(skill, &["skillId", "skill_id"]).filter(|&id| id > 0)?;
        let level = int(skill, &["level"]).filter(|&level| level > 0).unwrap_or(1);
        Some(CharaSkill { id, level })
    })
    .collect()
}

fn deck(trained: &Value) -> Vec<SupportCard> {
    let list = array(
        trained,
        &[
            "<SupportCardArray>k__BackingField",
            "supportCardArray",
            "support_card_array",
            "support_card_list",
            "supportCardList",
            "SupportCardArray",
        ],
    );
    let mut deck: Vec<_> = list
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, card)| {
            Some(SupportCard {
                position: int(card, &["<Position>k__BackingField", "position", "Position"])
                    .unwrap_or(i as i32 + 1),
                id: int(
                    card,
                    &[
                        "<SupportCardId>k__BackingField",
                        "supportCardId",
                        "support_card_id",
                        "SupportCardId",
                    ],
                )?,
                limit_break: int(
                    card,
                    &[
                        "<LimitBreakCount>k__BackingField",
                        "limitBreakCount",
                        "limit_break_count",
                        "LimitBreakCount",
                    ],
                )
                .unwrap_or(0),
            })
        })
        .collect();
    deck.sort_by_key(|card| card.position);
    deck
}

fn factors(value: Option<&Value>) -> Vec<(i32, i32)> {
    let list = value.and_then(Value::as_array).into_iter().flatten();
    list.filter_map(|factor| {
        let id = match factor {
            Value::Number(_) => number(factor)? as i32,
            _ => int(factor, &["factor_id", "factorId", "FactorId", "id"])?,
        };
        let level = int(factor, &["level", "factorLv", "FactorLv", "Level"]).filter(|&l| l > 0);
        Some((id, level.unwrap_or(id % 100)))
    })
    .collect()
}

fn parents(trained: &Value) -> Vec<Parent> {
    let list = get(
        trained,
        &[
            "<SuccessionCharaList>k__BackingField",
            "successionCharaList",
            "succession_chara_array",
            "succession_chara_list",
            "successionCharaArray",
            "SuccessionCharaList",
        ],
    );
    let list = list.and_then(|l| l.as_array().or_else(|| array(l, &["_items", "items"])));
    list.into_iter()
        .flatten()
        .filter_map(|parent| {
            let position =
                int(parent, &["position_id", "_positionId", "positionId", "PositionId"])?;
            matches!(position, 10..=12 | 20..=22).then(|| Parent {
                position,
                card_id: int(
                    parent,
                    &["card_id", "<CardId>k__BackingField", "cardId", "CardId"],
                )
                .unwrap_or(0),
                factors: factors(get(
                    parent,
                    &[
                        "factor_info_array",
                        "factor_data_array",
                        "<FactorDataArray>k__BackingField",
                        "factorDataArray",
                        "FactorDataArray",
                        "factor_id_array",
                    ],
                )),
            })
        })
        .collect()
}

fn display_name(horse: &Value, chara_id: i32, embedded: Option<String>) -> Option<String> {
    let db = Database::global();
    if let Some(name) = db.charas.get(&chara_id).filter(|n| !n.is_empty()) {
        return Some(name.clone());
    }
    let mob = int(horse, &["mob_id", "mobId"]).and_then(|id| db.text(59, id));
    mob.filter(|n| !n.is_empty()).map(str::to_owned).or(embedded)
}

/// Builds a runner from its race entry and, if known, its training record.
fn horse(data: &Value, trained: &Value, position: usize, course: Option<i32>) -> Horse {
    let aptitude = |keys: &[&str]| int(data, keys);
    let mut distance_aptitude = [
        aptitude(&["proper_distance_short"]),
        aptitude(&["proper_distance_mile"]),
        aptitude(&["proper_distance_middle"]),
        aptitude(&["proper_distance_long"]),
    ];
    let mut style_aptitude = [
        aptitude(&["proper_running_style_nige"]),
        aptitude(&["proper_running_style_senko"]),
        aptitude(&["proper_running_style_sashi"]),
        aptitude(&["proper_running_style_oikomi"]),
    ];
    let mut ground_aptitude =
        [aptitude(&["proper_ground_turf"]), aptitude(&["proper_ground_dirt"])];
    let running_style = int(data, &["running_style", "runningStyle"]).unwrap_or(0);

    // Compact entries carry a single aptitude per category, for this race only.
    let compact_distance = aptitude(&["apt_distance"]);
    let compact_style = aptitude(&["apt_style"]);
    if let Some(course) = GameData::global().course(course) {
        let slot = &mut distance_aptitude[distance_category(course.distance) - 1];
        *slot = slot.or(compact_distance);
        if let Some(slot) = ground_aptitude.get_mut((course.surface - 1).max(0) as usize) {
            *slot = slot.or(aptitude(&["apt_ground"]));
        }
    }
    let style_slot = if running_style == 5 { 1 } else { running_style };
    if let Some(slot) = usize::try_from(style_slot - 1).ok().and_then(|i| style_aptitude.get_mut(i))
    {
        *slot = slot.or(compact_style);
    }

    let stat = |keys: &[&str]| num(data, keys).unwrap_or(0.0);
    let stats = Stats {
        speed: stat(&["speed"]),
        stamina: stat(&["stamina"]),
        power: num(data, &["pow"]).filter(|&p| p != 0.0).unwrap_or(stat(&["power"])),
        guts: stat(&["guts"]),
        wisdom: stat(&["wiz"]),
    };
    let skills = skills(&data["skill_array"]);

    let supplied = num(data, &["rank_score", "rankScore"]).or_else(|| {
        num(trained, &["rank_score", "rankScore", "RankScore", "<RankScore>k__BackingField"])
    });
    let rank_score = supplied.filter(|&s| s > 0.0).unwrap_or_else(|| {
        let fill = |values: [Option<i32>; 4], compact: Option<i32>| {
            values.map(|v| v.or(compact).unwrap_or(0))
        };
        rank_score(
            &stats,
            &skills,
            fill(distance_aptitude, compact_distance),
            fill(style_aptitude, compact_style),
            int(data, &["rarity"]),
        )
    });

    let chara_id = int(data, &["chara_id", "charaId"]).unwrap_or(0);
    let modified_in_lobby =
        get(data, &["modified_in_lobby", "modifiedInLobby"]) == Some(&Value::Bool(true));
    Horse {
        index: int(data, &["frame_order", "frameOrder"])
            .filter(|&order| order > 0)
            .map_or(position, |order| order as usize - 1),
        name: display_name(data, chara_id, text(data, &["chara_name", "charaName"])),
        trainer: text(data, &["owner_trainer_name"]).or_else(|| text(data, &["trainer_name"])),
        viewer_id: num(data, &["viewer_id", "viewerId"]).unwrap_or(0.0) as i64,
        team_id: get(data, &["team_id"]).and_then(Value::as_i64),
        chara_id,
        card_id: int(data, &["card_id", "cardId"]).unwrap_or(0),
        mood: int(data, &["motivation"]).unwrap_or(3),
        running_style,
        gate: int(data, &["gate_no", "gateNo"]),
        popularity: int(data, &["popularity"]),
        stats,
        skills,
        distance_aptitude,
        style_aptitude,
        ground_aptitude,
        rank_score,
        fan_count: num(data, &["fan_count", "fanCount", "fans"]).or_else(|| {
            let keys = ["fan_count", "fanCount", "fans", "Fans", "<Fans>k__BackingField"];
            num(trained, &keys).filter(|&fans| fans >= 0.0)
        }),
        deck: if modified_in_lobby { vec![] } else { deck(trained) },
        parents: if modified_in_lobby { vec![] } else { parents(trained) },
        modified_in_lobby,
    }
}

fn season(value: Option<&Value>) -> Option<String> {
    let raw = match value? {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.trim().to_owned(),
        _ => return None,
    };
    Some(match raw.to_lowercase().as_str() {
        "" => return None,
        "1" | "5" | "cherryblossom" | "cherry_blossom" | "cherry blossom" => "Spring".into(),
        "2" => "Summer".into(),
        "3" | "fall" => "Autumn".into(),
        "4" => "Winter".into(),
        _ => raw,
    })
}

fn weather(value: Option<&Value>) -> Option<String> {
    let raw = match value? {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.trim().to_owned(),
        _ => return None,
    };
    Some(match raw.as_str() {
        "" | "0" => return None,
        "1" => "Sunny".into(),
        "2" => "Cloudy".into(),
        "3" => "Rainy".into(),
        "4" => "Snowy".into(),
        _ => raw,
    })
}

/// 1 = Firm, 2 = Good, 3 = Soft, 4 = Heavy. The string names are the game's
/// internal ones, where "Good" is the firmest ground.
fn condition(value: Option<&Value>) -> Option<i32> {
    let value = value?;
    if let Some(n) = number(value) {
        return Some(n as i32).filter(|&n| n > 0);
    }
    match value.as_str()? {
        "Good" => Some(1),
        "Soft" => Some(2),
        "Hard" => Some(3),
        "Bad" => Some(4),
        _ => None,
    }
}

fn details(json: &Value) -> TrackDetails {
    TrackDetails {
        condition: condition(get(
            json,
            &[
                "<GroundCondition>k__BackingField",
                "groundCondition",
                "ground_condition",
                "GroundCondition",
            ],
        )),
        weather: weather(get(json, &["<Weather>k__BackingField", "weather", "Weather"])),
        season: season(get(json, &["<Season>k__BackingField", "season", "Season"])),
    }
}

/// Zero-based indices of the runners that belong to the player.
fn own(json: &Value) -> Vec<usize> {
    let members = get(
        json,
        &[
            "<PlayerTeamMemberArray>k__BackingField",
            "playerTeamMemberArray",
            "player_team_member_array",
            "PlayerTeamMemberArray",
        ],
    );
    let Some(members) = members else { return Vec::new() };
    let single = std::slice::from_ref(members);
    let members = members.as_array().map_or(single, |list| list).iter();
    let index = |member| {
        let index = int(member, &["horseIndex", "horse_index"]).filter(|&i| i >= 0);
        let order = int(member, &["frame_order", "frameOrder"]).filter(|&i| i >= 1);
        index.or(order.map(|o| o - 1)).map(|i| i as usize)
    };
    members.filter_map(index).collect()
}

fn random_seed(json: &Value) -> Option<f64> {
    num(json, &["random_seed", "randomSeed", "RandomSeed", "<RandomSeed>k__BackingField"])
}

fn writer_version(json: &Value) -> Option<String> {
    text(json, &["horseACT_version"])
}

fn course_from_instance(id: Option<i32>) -> Option<i32> {
    let race = Database::global().race_instances.get(&id?)?;
    Some(race.course_set_id).filter(|&id| id != 0)
}

/// horseACT names some files `<race instance id>_….json`.
fn instance_from_file_name(name: &str) -> Option<i32> {
    let (digits, _) = name.split_once('_')?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn build(mut race: Race, scenario: &str, mut horses: Vec<Horse>) -> Result<Race> {
    race.sim = decode_base64(scenario).map_err(|e| e.to_string())?;
    let runners = race.sim.results.len();
    if runners == 0 || race.sim.frames.is_empty() {
        return Err("The replay in this file is empty.".into());
    }
    if !race.sim.is_consistent() {
        return Err("The replay in this file is damaged.".into());
    }
    race.sim.freeze_hp_at_finish();
    horses.retain(|h| h.index < runners);
    horses.sort_by_key(|h| h.index);
    horses.dedup_by_key(|h| h.index);
    if horses.is_empty() {
        return Err(EMPTY.into());
    }
    race.own.retain(|&p| p < runners);
    race.player = race.own.first().copied();
    race.horses = horses;
    Ok(race)
}

/// Runner entries that horseACT wrote without their training record.
fn lacks_training_data(member: &Value) -> bool {
    let response = get(member, &["responseHorseData", "_responseHorseData"]);
    let response = response.unwrap_or(&Value::Null);
    let is_npc = int(response, &["mob_id"]).is_some_and(|id| id > 0)
        || int(response, &["chara_id"]).or(int(member, &["charaId"])) == Some(1)
        || response["npc_type"].as_i64().is_some_and(|t| !matches!(t, 11 | 20 | 21 | 22));
    if is_npc {
        return false;
    }
    ["trainedCharaData", "TrainedCharaData", "<TrainedCharaData>k__BackingField"]
        .iter()
        .find_map(|key| member.get(key))
        .is_some_and(|t| t.is_null() || t.as_object().is_some_and(Map::is_empty))
}

fn parse_act(json: &Value, members: &[Value]) -> Result<Race> {
    let course_set = get(json, &["<RaceCourseSet>k__BackingField", "raceCourseSet"]);
    let course_set = course_set.unwrap_or(&Value::Null);
    let course_id = int(course_set, &["<Id>k__BackingField", "id", "Id"]);
    let lane_keys = ["<LaneDistanceMax>k__BackingField", "LaneDistanceMax", "laneDistanceMax"];
    let db = Database::global();

    let horses: Vec<Horse> = members
        .iter()
        .enumerate()
        .filter_map(|(position, member)| {
            let data = get(member, &["_responseHorseData", "responseHorseData"])?;
            let trained = get(member, &["<TrainedCharaData>k__BackingField", "trainedCharaData"]);
            let mut out = horse(data, trained.unwrap_or(&Value::Null), position, None);
            // The race model's own name wins over the ids in the response.
            let race_name = text(member, &["charaName", "chara_name"]);
            let by_name = race_name.as_deref().and_then(|n| db.chara_id_by_name(n));
            let by_member =
                int(member, &["charaId", "chara_id"]).filter(|id| db.charas.contains_key(id));
            out.chara_id = by_name.or(by_member).unwrap_or(out.chara_id);
            let embedded = race_name.or_else(|| text(data, &["chara_name", "charaName"]));
            out.name = display_name(data, out.chara_id, embedded);
            Some(out)
        })
        .collect();
    if horses.is_empty() {
        return Err(EMPTY.into());
    }
    let scenario = text(json, &["<SimDataBase64>k__BackingField", "simDataBase64"]);
    let race = Race {
        course_id,
        lane_distance_max: num(course_set, &lane_keys).or_else(|| num(json, &lane_keys)),
        random_seed: random_seed(json),
        race_type: text(json, &["<RaceType>k__BackingField", "raceType"]),
        details: details(json),
        own: own(json),
        writer_version: writer_version(json),
        missing_training_data: members.iter().any(lacks_training_data),
        ..Race::default()
    };
    build(race, &scenario.ok_or(NO_REPLAY)?, horses)
}

/// Finds the training record belonging to a race entry.
fn find_trained<'a>(data: &Value, position: usize, list: &'a [Value]) -> &'a Value {
    let viewer = num(data, &["viewer_id", "viewerId"]);
    let card = num(data, &["card_id", "cardId"]);
    let id = num(data, &["trained_chara_id", "trainedCharaId", "owner_trained_chara_id"]);
    let by_owner = || {
        let (viewer, card) = (viewer?, card?);
        list.iter().find(|t| {
            num(t, &["viewer_id", "viewerId"]) == Some(viewer)
                && num(t, &["card_id", "cardId"]) == Some(card)
        })
    };
    let by_id = || {
        let id = id.filter(|&id| id > 0.0)?;
        list.iter().rev().find(|t| {
            [
                "trained_chara_id",
                "trainedCharaId",
                "owner_trained_chara_id",
                "ownerTrainedCharaId",
                "id",
            ]
            .iter()
            .any(|key| num(t, &[key]) == Some(id))
        })
    };
    by_owner().or_else(by_id).or_else(|| list.get(position)).unwrap_or(&Value::Null)
}

fn parse_api(json: &Value, entries: &[Value], file_name: &str) -> Result<Race> {
    let scenario = text(json, &["race_scenario", "raceScenario"]).ok_or(NO_REPLAY)?;
    let trained = array(json, &["trained_chara_array", "trainedCharaArray"]);
    let trained = trained.map_or(&[][..], |list| list);
    let course_set = get(json, &["race_course_set", "raceCourseSet", "RaceCourseSet"]);
    let course_set = course_set.unwrap_or(&Value::Null);
    let instance = int(json, &["race_instance_id", "raceInstanceId", "RaceInstanceId"]);
    let course_id = int(course_set, &["id", "Id"])
        .or_else(|| int(json, &["course_id", "courseId"]))
        .filter(|&id| id != 0)
        .or_else(|| course_from_instance(instance))
        .or_else(|| course_from_instance(instance_from_file_name(file_name)));
    let horses: Vec<Horse> = entries
        .iter()
        .enumerate()
        .filter(|(_, data)| data.is_object())
        .map(|(i, data)| horse(data, find_trained(data, i, trained), i, course_id))
        .collect();
    let lane_keys = ["lane_distance_max", "LaneDistanceMax"];
    let race = Race {
        course_id,
        lane_distance_max: num(course_set, &lane_keys).or_else(|| num(json, &lane_keys)),
        random_seed: random_seed(json),
        race_type: text(json, &["race_type", "raceType", "RaceType"]),
        details: details(json),
        own: own(json),
        writer_version: writer_version(json),
        ..Race::default()
    };
    build(race, &scenario, horses)
}

fn parse_team_trial(json: &Value, start: &Value, result: &Value, position: usize) -> Result<Race> {
    let number_in_file = position + 1;
    let entries = array(start, &["race_horse_data_array"])
        .ok_or_else(|| format!("Team Trials race {number_in_file} is missing uma data."))?;
    let scenario = text(result, &["race_scenario"])
        .ok_or_else(|| format!("Team Trials race {number_in_file} is missing replay data."))?;
    let course_id = course_from_instance(int(start, &["race_instance_id"]));

    let mut order_by_chara = HashMap::new();
    for entry in array(result, &["chara_result_array"]).into_iter().flatten() {
        let order = int(entry, &["frame_order"]).filter(|&o| o > 0);
        if let Some(id) = num(entry, &["trained_chara_id"]) {
            order_by_chara.insert(id as i64, order);
        }
    }
    let horses: Vec<Horse> = entries
        .iter()
        .filter(|data| !data.is_null())
        .enumerate()
        .map(|(i, data)| {
            let mut horse = horse(data, &Value::Null, i, course_id);
            let id = num(data, &["trained_chara_id"]).map(|id| id as i64);
            if let Some(Some(order)) = id.and_then(|id| order_by_chara.get(&id)) {
                horse.index = *order as usize - 1;
            }
            horse
        })
        .collect();

    let round = int(result, &["round"]).or(int(start, &["round"]));
    let score = num(result, &["team_total_score"]);
    let mut label = format!("Race {}", round.unwrap_or(number_in_file as i32));
    if let Some(score) = score {
        label += &format!(" - {} pts", thousands(score));
    }
    let race = Race {
        label: Some(label),
        team_score: score,
        course_id,
        random_seed: random_seed(start).or_else(|| random_seed(result)),
        race_type: Some("Team Trials".into()),
        details: details(start),
        writer_version: writer_version(json),
        ..Race::default()
    };
    build(race, &scenario, horses).map_err(|e| format!("Team Trials race {number_in_file}: {e}"))
}

/// `1234567` → `1,234,567`
pub fn thousands(value: f64) -> String {
    let digits = format!("{:.0}", value.abs());
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    if value < 0.0 { format!("-{out}") } else { out }
}

/// Parses a race file. Team Trials files hold several races, all others one.
pub fn parse_race_file(raw: &str, file_name: &str) -> Result<Vec<Race>> {
    parse_race(parse_text(raw)?, file_name)
}

/// Like [`parse_race_file`], for contents that are in memory already.
pub fn parse_race(json: Value, file_name: &str) -> Result<Vec<Race>> {
    let json = normalize(json);
    if let (Some(starts), Some(results)) = (
        array(&json, &["race_start_params_array"]),
        array(&json, &["race_result_array"]),
    ) {
        let races: Result<Vec<Race>> = starts
            .iter()
            .zip(results)
            .enumerate()
            .map(|(i, (start, result))| parse_team_trial(&json, start, result, i))
            .collect();
        return races.and_then(|races| {
            if races.is_empty() { Err("This Team Trials file has no races.".into()) } else { Ok(races) }
        });
    }
    if get(&json, &["race_scenario", "raceScenario"]).is_some() {
        if let Some(entries) = array(&json, &["race_horse_data_array", "raceHorseDataArray"]) {
            return parse_api(&json, entries, file_name).map(|race| vec![race]);
        }
    }
    if let Some(members) = array(&json, &["<RaceHorse>k__BackingField", "raceHorse"]) {
        return parse_act(&json, members).map(|race| vec![race]);
    }
    Err(NO_RUNNERS.into())
}
