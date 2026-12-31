//! User settings, stored as JSON in Hachimi's folder.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// What the interface runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// Mouse and keyboard.
    Desktop,
    /// Touch screen. A round button takes the place of the keys.
    Phone,
}

pub const FILE_NAME: &str = "furlong.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Windows virtual-key code that opens and closes the window.
    pub toggle_key: u16,
    /// Folder for saved races; empty for the usual one.
    pub race_folder: String,
    /// Read races from the game and save them.
    pub record: bool,
    /// Also record career races.
    pub record_career: bool,
    /// Load a race as soon as it has been saved.
    pub auto_load: bool,
    /// Cover the results of races that were saved while the game is running.
    pub hide_results: bool,
    pub notify: bool,
    pub ui_scale: f32,
    /// Show the round button on phones.
    pub button: bool,
    /// Its size, as a share of the usual one.
    pub button_size: f32,
    /// Where the player has put the window, for a sideways and an upright screen:
    /// left, top, width and height as shares of the screen.
    pub window_wide: Option<[f32; 4]>,
    pub window_tall: Option<[f32; 4]>,
    pub hud: HudSettings,
    pub replay: ReplaySettings,
    pub graph: GraphSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            toggle_key: 0x77,
            race_folder: String::new(),
            record: true,
            record_career: true,
            auto_load: true,
            hide_results: true,
            notify: true,
            ui_scale: 1.0,
            button: true,
            button_size: 1.0,
            window_wide: None,
            window_tall: None,
            hud: HudSettings::default(),
            replay: ReplaySettings::default(),
            graph: GraphSettings::default(),
        }
    }
}

/// A part of the overlay that can be moved on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Panel {
    Course,
    Runners,
    Own,
    Skills,
}

impl Panel {
    pub const ALL: [Panel; 4] = [Panel::Course, Panel::Runners, Panel::Own, Panel::Skills];

    pub fn name(self) -> &'static str {
        match self {
            Panel::Course => "Course",
            Panel::Runners => "Standings",
            Panel::Own => "Your umas",
            Panel::Skills => "Latest skills",
        }
    }
}

/// Where the panels are: 0 is the left or upper edge, 1 the right or lower one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Positions {
    course: [f32; 2],
    runners: [f32; 2],
    own: [f32; 2],
    skills: [f32; 2],
}

impl Positions {
    /// Sideways window.
    const WIDE: Self =
        Self { course: [0.5, 0.0], runners: [0.0, 0.5], own: [1.0, 1.0], skills: [1.0, 0.25] };
    /// Upright window.
    const TALL: Self =
        Self { course: [0.5, 0.0], runners: [0.0, 0.25], own: [0.0, 1.0], skills: [1.0, 1.0] };
}

impl Default for Positions {
    fn default() -> Self {
        Self::WIDE
    }
}

/// The overlay during races.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HudSettings {
    pub enabled: bool,
    /// Virtual-key code that shows and hides it.
    pub key: u16,
    pub course: bool,
    pub runners: bool,
    pub own: bool,
    pub latest_skills: bool,
    /// Columns of the standings.
    pub hp: bool,
    pub speed: bool,
    pub gap: bool,
    pub skills: bool,
    pub size: f32,
    /// Of the background.
    pub opacity: f32,
    wide: Positions,
    tall: Positions,
}

impl Default for HudSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            key: 0x78,
            course: true,
            runners: true,
            own: true,
            latest_skills: true,
            hp: true,
            speed: true,
            gap: true,
            skills: true,
            size: 1.0,
            opacity: 0.72,
            wide: Positions::WIDE,
            tall: Positions::TALL,
        }
    }
}

pub const HUD_SIZE: std::ops::RangeInclusive<f32> = 0.6..=2.0;

impl HudSettings {
    pub fn shown(&mut self, panel: Panel) -> &mut bool {
        match panel {
            Panel::Course => &mut self.course,
            Panel::Runners => &mut self.runners,
            Panel::Own => &mut self.own,
            Panel::Skills => &mut self.latest_skills,
        }
    }

    pub fn position_mut(&mut self, panel: Panel, wide: bool) -> &mut [f32; 2] {
        let positions = if wide { &mut self.wide } else { &mut self.tall };
        match panel {
            Panel::Course => &mut positions.course,
            Panel::Runners => &mut positions.runners,
            Panel::Own => &mut positions.own,
            Panel::Skills => &mut positions.skills,
        }
    }

    pub fn reset_positions(&mut self) {
        (self.wide, self.tall) = (Positions::WIDE, Positions::TALL);
    }

    /// Repairs values from a file that somebody has edited.
    fn check(&mut self) {
        let limit = |value: &mut f32, low: f32, high: f32, default: f32| {
            *value = if value.is_finite() { value.clamp(low, high) } else { default };
        };
        limit(&mut self.size, *HUD_SIZE.start(), *HUD_SIZE.end(), 1.0);
        limit(&mut self.opacity, 0.0, 1.0, 0.72);
        for wide in [true, false] {
            for panel in Panel::ALL {
                for value in self.position_mut(panel, wide) {
                    limit(value, 0.0, 1.0, 0.5);
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReplaySettings {
    pub skills: bool,
    pub skill_timers: bool,
    pub blocked: bool,
    pub slopes: bool,
    pub speed: bool,
    pub acceleration: bool,
    pub heuristics: bool,
    pub course_events: bool,
    pub position_keep: bool,
    pub course_map: bool,
    /// Metres of the course that are visible at once.
    pub camera: f64,
}

impl Default for ReplaySettings {
    fn default() -> Self {
        Self {
            skills: true,
            skill_timers: false,
            blocked: true,
            slopes: true,
            speed: false,
            acceleration: false,
            heuristics: false,
            course_events: true,
            position_keep: false,
            course_map: false,
            camera: 80.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GraphSettings {
    pub skills: bool,
    pub targeted_skills: bool,
    pub blocks: bool,
    pub rushed: bool,
    pub other_events: bool,
}

impl Default for GraphSettings {
    fn default() -> Self {
        Self { skills: true, targeted_skills: true, blocks: true, rushed: true, other_events: true }
    }
}

pub const UI_SCALE: std::ops::RangeInclusive<f32> = 0.5..=2.5;
pub const BUTTON_SIZE: std::ops::RangeInclusive<f32> = 0.5..=2.0;

/// Keys offered for opening the window.
pub const KEYS: [(u16, &str); 19] = [
    (0x70, "F1"),
    (0x71, "F2"),
    (0x72, "F3"),
    (0x73, "F4"),
    (0x74, "F5"),
    (0x75, "F6"),
    (0x76, "F7"),
    (0x77, "F8"),
    (0x78, "F9"),
    (0x7A, "F11"),
    (0x7B, "F12"),
    (0x2D, "Insert"),
    (0x2E, "Delete"),
    (0x24, "Home"),
    (0x23, "End"),
    (0x21, "Page Up"),
    (0x22, "Page Down"),
    (0x13, "Pause"),
    (0x91, "Scroll Lock"),
];

pub fn key_name(key: u16) -> &'static str {
    KEYS.iter().find(|(code, _)| *code == key).map_or("custom key", |(_, name)| name)
}

impl Settings {
    /// What a new player starts with.
    pub fn usual(platform: Platform) -> Self {
        let mut settings = Self::default();
        if platform == Platform::Phone {
            settings.hud.size = 0.85;
        }
        settings
    }

    /// Settings from `folder`, or the defaults if there are none.
    pub fn load(folder: &Path, platform: Platform) -> Self {
        let text = std::fs::read_to_string(folder.join(FILE_NAME)).unwrap_or_default();
        let mut settings: Settings =
            serde_json::from_str(&text).unwrap_or_else(|_| Settings::usual(platform));
        if !settings.ui_scale.is_finite() {
            settings.ui_scale = 1.0;
        }
        settings.ui_scale = settings.ui_scale.clamp(*UI_SCALE.start(), *UI_SCALE.end());
        if !settings.replay.camera.is_finite() {
            settings.replay.camera = 80.0;
        }
        if !settings.button_size.is_finite() {
            settings.button_size = 1.0;
        }
        settings.button_size =
            settings.button_size.clamp(*BUTTON_SIZE.start(), *BUTTON_SIZE.end());
        for window in [&mut settings.window_wide, &mut settings.window_tall] {
            let sane = |w: &[f32; 4]| {
                w.iter().all(|v| (-0.01..=1.01).contains(v)) && w[2] > 0.05 && w[3] > 0.05
            };
            *window = window.filter(sane);
        }
        settings.hud.check();
        settings
    }

    pub fn save(&self, folder: &Path) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(folder.join(FILE_NAME), text)
    }

    /// Where races are saved and looked for, unless the player has chosen another
    /// folder: `Documents\Saved races`, or next to the settings on a phone.
    pub fn race_folder(&self, platform: Platform, settings: &Path) -> PathBuf {
        if !self.race_folder.trim().is_empty() {
            return PathBuf::from(self.race_folder.trim());
        }
        if platform == Platform::Phone {
            return settings.join("Saved races");
        }
        let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
        PathBuf::from(home.unwrap_or_default()).join("Documents").join("Saved races")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("furlong-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn settings_survive_a_round_trip() {
        let folder = folder("settings");
        assert_eq!(Settings::load(&folder, Platform::Desktop), Settings::default());
        let changed = Settings { toggle_key: 0x2D, hide_results: false, ..Settings::default() };
        changed.save(&folder).unwrap();
        assert_eq!(Settings::load(&folder, Platform::Desktop), changed);
        std::fs::write(folder.join(FILE_NAME), r#"{"ui_scale": 90, "unknown": 1}"#).unwrap();
        assert_eq!(Settings::load(&folder, Platform::Desktop).ui_scale, 2.5);
        std::fs::write(folder.join(FILE_NAME), "{ broken").unwrap();
        assert_eq!(Settings::load(&folder, Platform::Desktop), Settings::default());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn races_go_to_the_documents_or_the_chosen_folder() {
        let folder = Path::new("/data/hachimi");
        let phone = Settings::default().race_folder(Platform::Phone, folder);
        assert_eq!(phone, folder.join("Saved races"));
        let usual = Settings::default().race_folder(Platform::Desktop, folder);
        assert!(usual.ends_with(Path::new("Documents").join("Saved races")));
        let own = Settings { race_folder: " E:\\Mine ".into(), ..Settings::default() };
        assert_eq!(own.race_folder(Platform::Desktop, folder), Path::new("E:\\Mine"));
    }

    #[test]
    fn broken_overlay_settings_are_repaired() {
        let folder = folder("hud");
        let text = r#"{"hud": {"size": 99, "opacity": -3, "wide": {"own": [7, 0.5]}}}"#;
        std::fs::write(folder.join(FILE_NAME), text).unwrap();
        let mut hud = Settings::load(&folder, Platform::Desktop).hud;
        assert_eq!((hud.size, hud.opacity), (2.0, 0.0));
        assert_eq!(*hud.position_mut(Panel::Own, true), [1.0, 0.5]);
        assert_eq!(*hud.position_mut(Panel::Own, false), Positions::TALL.own);
        let text = r#"{"button_size": 0, "window_wide": [0, 0, 7, 1], "window_tall": [0.1, 0, 0.5, 1]}"#;
        std::fs::write(folder.join(FILE_NAME), text).unwrap();
        let settings = Settings::load(&folder, Platform::Phone);
        assert_eq!((settings.button_size, settings.window_wide), (0.5, None));
        assert_eq!(settings.window_tall, Some([0.1, 0.0, 0.5, 1.0]));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
