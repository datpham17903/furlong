//! Player-facing names, as the English version of the game uses them.

pub fn running_style(style: i32) -> &'static str {
    match style {
        1 => "Front Runner",
        2 => "Pace Chaser",
        3 => "Late Surger",
        4 => "End Closer",
        _ => "None",
    }
}

pub fn mood(mood: i32) -> &'static str {
    match mood {
        1 => "Awful",
        2 => "Bad",
        3 => "Normal",
        4 => "Good",
        5 => "Great",
        _ => "Unknown",
    }
}

pub fn aptitude(value: Option<i32>) -> &'static str {
    match value {
        Some(1) => "G",
        Some(2) => "F",
        Some(3) => "E",
        Some(4) => "D",
        Some(5) => "C",
        Some(6) => "B",
        Some(7) => "A",
        Some(8) => "S",
        _ => "-",
    }
}

pub fn ground_condition(value: i32) -> &'static str {
    match value {
        1 => "Firm",
        2 => "Good",
        3 => "Soft",
        4 => "Heavy",
        _ => "Unknown ground",
    }
}

pub fn surface(value: i32) -> &'static str {
    match value {
        1 => "Turf",
        2 => "Dirt",
        _ => "Unknown",
    }
}

/// Name for the replay's rush modes.
pub fn rushed(mode: i32) -> &'static str {
    match mode {
        1 => "Rushed (Late)",
        2 => "Rushed (Pace)",
        3 => "Rushed (Front)",
        4 => "Rushed (Speed up)",
        _ => "Rushed",
    }
}

/// Race events other than skills, by [`crate::sim::event_type`].
pub fn race_event(kind: i32) -> Option<&'static str> {
    Some(match kind {
        4 => "Spot Struggle",
        5 => "Dueling",
        6 => "Conserve Power",
        7 => "Stamina Limit Break",
        8 => "Pre-Spurt Compete",
        9 => "Stamina Keep",
        10 => "Secure Lead",
        12 => "Zenkai Spurt",
        13 => "Unknown",
        _ => return None,
    })
}

/// `1:23.4567`
pub fn time(seconds: f64) -> String {
    let minutes = (seconds / 60.0).floor();
    format!("{minutes:.0}:{:07.4}", seconds - minutes * 60.0)
}

/// Corner number (1–4), counted back from the final corner.
pub fn corner_number(index: usize, count: usize) -> usize {
    (index as isize - count as isize).rem_euclid(4) as usize + 1
}
