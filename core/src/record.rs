//! Saves races that were read from the game.
//!
//! The folders and the structure of the files are those of horseACT, so that
//! hakuraku's website can open the files as well.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::gamedata::GameData;
use crate::tracks::course_name;

/// Local time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

/// Turns the name of a field in the game into the one used in the files:
/// `<RaceHorse>k__BackingField` and `_raceHorse` both become `raceHorse`.
pub fn field_name(raw: &str) -> String {
    let name = raw.trim_start_matches('_');
    let name = name
        .strip_prefix('<')
        .and_then(|rest| rest.split_once('>'))
        .map_or(name, |(property, _)| property.trim_start_matches('_'));
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The folder for a kind of race, by the game's name for it.
pub fn category(race_type: Option<&str>) -> &'static str {
    match race_type {
        Some("RoomMatch") => "Room match",
        Some("Champions") => "Champions meeting",
        Some("Practice") => "Practice room",
        Some("Single") => "Career",
        Some("TeamStadium") => "Team trials",
        _ => "Other",
    }
}

/// The replay, which tells races apart. Team Trials have several; one will do.
fn replay(race: &Value) -> Option<&str> {
    let replay = race["simDataBase64"].as_str();
    replay
        .or_else(|| race["race_result_array"][0]["race_scenario"].as_str())
        .filter(|text| !text.is_empty())
}

pub fn is_team_trial(race: &Value) -> bool {
    race["race_result_array"].is_array() && race["race_start_params_array"].is_array()
}

/// A short text that is the same whenever the same race is recorded, or `None`
/// if there is no replay.
pub fn fingerprint(race: &Value) -> Option<String> {
    let hash = replay(race)?.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    Some(format!("{:08x}", (hash >> 32) as u32 ^ hash as u32))
}

/// File name without the winner, so that a list of files spoils nothing.
fn file_name(race: &Value, moment: Moment, fingerprint: &str) -> String {
    let title = if is_team_trial(race) {
        "Team Trials".to_owned()
    } else {
        let id = race["raceCourseSet"]["id"].as_i64().and_then(|id| i32::try_from(id).ok());
        GameData::global().course(id).map_or_else(|| "Race".to_owned(), course_name)
    };
    let safe = |c: char| if c.is_alphanumeric() || " -().".contains(c) { c } else { ' ' };
    let title: String = title.chars().map(safe).collect();
    let Moment { year, month, day, hour, minute, second } = moment;
    // No underscore: a number in front of one is read as the id of the race.
    format!(
        "{year:04}-{month:02}-{day:02} {hour:02}-{minute:02}-{second:02} {} [{fingerprint}].json",
        title.trim()
    )
}

/// Saves a race below `folder`. A race that is there already is replaced, for
/// example after watching a replay again.
pub fn save(folder: &Path, race: &Value, moment: Moment) -> io::Result<PathBuf> {
    let missing = || io::Error::new(io::ErrorKind::InvalidData, "the race has no replay");
    let fingerprint = fingerprint(race).ok_or_else(missing)?;
    let category =
        if is_team_trial(race) { "Team trials" } else { category(race["raceType"].as_str()) };
    let folder = folder.join(category);
    std::fs::create_dir_all(&folder)?;
    let ending = format!("[{fingerprint}].json");
    let earlier = std::fs::read_dir(&folder)?
        .flatten()
        .find(|item| item.file_name().to_string_lossy().ends_with(&ending))
        .map(|item| item.path());
    let path = earlier.unwrap_or_else(|| folder.join(file_name(race, moment, &fingerprint)));
    // Never leaves a half-written race behind.
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, serde_json::to_vec(race)?)?;
    std::fs::rename(&temporary, &path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MOMENT: Moment =
        Moment { year: 2026, month: 3, day: 9, hour: 20, minute: 5, second: 7 };

    #[test]
    fn names_of_fields_are_cleaned() {
        for (raw, clean) in [
            ("<RaceHorse>k__BackingField", "raceHorse"),
            ("<_charaName>k__BackingField", "charaName"),
            ("_responseHorseData", "responseHorseData"),
            ("trained_chara_id", "trained_chara_id"),
            ("FactorId", "factorId"),
            ("_", ""),
        ] {
            assert_eq!(field_name(raw), clean);
        }
    }

    #[test]
    fn races_are_saved_once_and_without_spoilers() {
        let folder = std::env::temp_dir().join(format!("furlong-record-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let race = json!({
            "raceType": "RoomMatch", "simDataBase64": "abc", "raceCourseSet": {"id": 10101},
            "raceHorse": [{"charaName": "Silence Suzuka", "finishOrder": 0}],
        });
        let path = save(&folder, &race, MOMENT).unwrap();
        assert_eq!(path.parent().unwrap(), folder.join("Room match"));
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("2026-03-09 20-05-07 "), "{name}");
        assert!(!name.contains("Suzuka") && !name.contains('_'), "{name}");
        // The same race later on, then another one.
        let later = Moment { day: 10, ..MOMENT };
        assert_eq!(save(&folder, &race, later).unwrap(), path);
        let mut other = race.clone();
        other["simDataBase64"] = "abd".into();
        assert_ne!(save(&folder, &other, MOMENT).unwrap(), path);
        assert_eq!(std::fs::read_dir(folder.join("Room match")).unwrap().count(), 2);
        assert!(save(&folder, &json!({"raceType": "Single"}), MOMENT).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn team_trials_have_their_own_folder() {
        let folder = std::env::temp_dir().join(format!("furlong-trials-{}", std::process::id()));
        let race = json!({
            "race_start_params_array": [{}], "race_result_array": [{"race_scenario": "abc"}],
        });
        let path = save(&folder, &race, MOMENT).unwrap();
        assert_eq!(path.parent().unwrap(), folder.join("Team trials"));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
