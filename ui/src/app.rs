//! The window and its tabs.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use egui::{vec2, Align, Color32, Context, Layout, Rect, RichText, ScrollArea, Ui};
use furlong_core::json::thousands;
use furlong_core::labels;
use furlong_core::tracks::CourseSource;
use serde_json::Value;

use crate::icons::{self, Icons};
use crate::hud::{Clock, Hud};
use crate::library::{Entry, Event, Library};
use crate::settings::{
    key_name, HudSettings, Panel, Platform, Settings, HUD_SIZE, KEYS, UI_SCALE,
};
use crate::theme::{self, muted, small, strong};
use crate::view::RaceView;
use crate::{breakdown, graph, replay, table};

const HORSEACT_VERSION: &str = "1.1.7";
const KNOWN_SIM_VERSION: i32 = 100_000_002;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Results,
    Replay,
    Graphs,
    Races,
    Settings,
}

impl Tab {
    const ALL: [(Tab, &str); 5] = [
        (Tab::Results, "Results"),
        (Tab::Replay, "Replay"),
        (Tab::Graphs, "Graphs"),
        (Tab::Races, "Races"),
        (Tab::Settings, "Settings"),
    ];
}

/// Whether the plugin reads races from the game itself.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Recorder {
    /// The game is not ready yet.
    #[default]
    Starting,
    Ready,
    Failed(String),
}

/// Interface state of one race.
struct RaceState {
    table: table::State,
    replay: replay::State,
    graph: graph::State,
    breakdown: Option<usize>,
    /// A course the user picked that is still being analysed.
    pending: bool,
}

impl RaceState {
    fn new(view: &RaceView) -> Self {
        Self {
            table: table::State::default(),
            replay: replay::State::default(),
            graph: graph::State::new(view.focus()),
            breakdown: None,
            pending: false,
        }
    }
}

struct Document {
    path: PathBuf,
    title: String,
    races: Vec<(RaceView, RaceState)>,
    selected: usize,
    /// The results are covered until the user wants to see them.
    hidden: bool,
}

pub struct App {
    pub open: bool,
    pub tab: Tab,
    pub recorder: Recorder,
    hud: Hud,
    /// Number of the race that the overlay follows.
    live: u64,
    platform: Platform,
    /// Folder that holds the settings file.
    folder: PathBuf,
    settings: Settings,
    saved: Settings,
    save_error: Option<String>,
    library: Library,
    entries: Vec<Entry>,
    /// New races whose results have not been shown yet.
    unseen: HashSet<PathBuf>,
    /// Set while the race folder does not exist.
    missing_folder: Option<PathBuf>,
    category: Option<String>,
    search: String,
    folder_input: String,
    scale_input: f32,
    document: Option<Document>,
    loading: Option<PathBuf>,
    error: Option<String>,
    icons: Icons,
    notices: Vec<String>,
    styled: bool,
    /// When the overlay was last drawn during a race.
    hud_shown: Option<Instant>,
    /// Where the window was in the last frame, in points.
    rect: Option<Rect>,
}

impl App {
    /// `folder` is where Hachimi keeps its files.
    pub fn new(folder: PathBuf, platform: Platform) -> Self {
        let settings = Settings::load(&folder, platform);
        let _ = std::thread::Builder::new().name("furlong-fonts".into()).spawn(theme::preload);
        Self {
            open: false,
            tab: Tab::Races,
            recorder: Recorder::default(),
            hud: Hud::default(),
            live: 0,
            platform,
            unseen: HashSet::new(),
            library: Library::new(settings.race_folder(platform, &folder)),
            entries: Vec::new(),
            missing_folder: None,
            category: None,
            search: String::new(),
            folder_input: settings.race_folder.clone(),
            scale_input: settings.ui_scale,
            document: None,
            loading: None,
            error: None,
            icons: Icons::default(),
            notices: Vec::new(),
            styled: false,
            hud_shown: None,
            rect: None,
            save_error: None,
            saved: settings.clone(),
            settings,
            folder,
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Folder that new races are saved in.
    pub fn race_folder(&self) -> PathBuf {
        self.settings.race_folder(self.platform, &self.folder)
    }

    fn is_phone(&self) -> bool {
        self.platform == Platform::Phone
    }

    pub fn toggle(&mut self) {
        self.open = !self.open || self.hud.arranging;
        self.hud.arranging = false;
    }

    /// Shows or hides the overlay during races.
    pub fn toggle_hud(&mut self) {
        if std::mem::take(&mut self.hud.arranging) {
            return;
        }
        self.settings.hud.enabled = !self.settings.hud.enabled;
        let state = if self.settings.hud.enabled { "on" } else { "off" };
        self.notices.push(format!("Race overlay {state}"));
        self.save_settings();
    }

    /// The game is about to show this race.
    pub fn start_race(&mut self, race: Arc<Value>) {
        self.live += 1;
        self.hud.expect();
        self.library.analyse_live(self.live, race);
    }

    /// Tells the overlay where the game is in the race. Call it once per frame.
    pub fn set_clock(&mut self, clock: Option<Clock>) {
        self.hud.set_clock(clock, Instant::now());
    }

    /// Whether [`Self::show`] would draw anything.
    pub fn is_visible(&self) -> bool {
        // A moment longer than the race, so that the overlay can fade out.
        self.takes_input()
            || self.hud_shown.is_some_and(|at| at.elapsed() < Duration::from_millis(600))
            || self.follows_race()
    }

    fn follows_race(&self) -> bool {
        self.settings.hud.enabled && self.hud.is_live(Instant::now())
    }

    /// Whether mouse and keyboard may be meant for the interface.
    pub fn takes_input(&self) -> bool {
        self.open || self.hud.arranging
    }

    /// Whether the panels of the overlay are being moved, anywhere on the screen.
    pub fn is_arranging(&self) -> bool {
        self.hud.arranging
    }

    /// Messages for the player, to be shown by the game overlay.
    pub fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }

    /// Whether key presses should go to the interface instead of the game.
    pub fn wants_keyboard(&self, ctx: &Context) -> bool {
        self.open
            && (ctx.text_edit_focused()
                || (self.tab == Tab::Replay && ctx.is_pointer_over_egui()))
    }

    /// The area of the window while it is open, in points.
    pub fn window_rect(&self) -> Option<Rect> {
        self.rect.filter(|_| self.open)
    }

    /// Forgets everything that belongs to the old `Context`, before a new one
    /// is used.
    pub fn reset_graphics(&mut self) {
        self.icons = Icons::default();
        self.styled = false;
    }

    pub fn open_file(&mut self, path: PathBuf) {
        self.load(path, false);
    }

    fn load(&mut self, path: PathBuf, live: bool) {
        self.library.load(path.clone(), live);
        self.loading = Some(path);
        self.error = None;
    }

    /// Whether a requested race is still being read or analysed.
    pub fn is_busy(&self) -> bool {
        let pending = |d: &Document| d.races.iter().any(|(_, state)| state.pending);
        self.loading.is_some() || self.document.as_ref().is_some_and(pending)
    }

    /// Picks up new races and finished work. Call it regularly, also while the
    /// window is closed. Returns whether there was something new.
    pub fn poll(&mut self) -> bool {
        let mut is_new = false;
        while let Some(event) = self.library.poll() {
            is_new = true;
            match event {
                Event::Entries(entries) => {
                    self.entries = entries;
                    self.missing_folder = None;
                }
                Event::NoFolder(folder) => {
                    self.entries.clear();
                    self.missing_folder = Some(folder);
                }
                Event::New(entry) => {
                    if self.settings.hide_results && !self.is_shown(&entry.path) {
                        self.unseen.insert(entry.path.clone());
                    }
                    if self.settings.auto_load {
                        self.load(entry.path, true);
                    } else {
                        self.notify("New race saved");
                    }
                }
                Event::Loaded { path, live, races } => self.loaded(path, live, races),
                Event::Live { number, view } => {
                    // A race without an overlay still ends up in the list, where
                    // the reason is shown.
                    if let Some(view) = view.ok().filter(|_| number == self.live) {
                        self.hud.set_view(*view);
                    }
                }
                Event::Analysed { path, index, view } => {
                    let document = self.document.as_mut().filter(|d| d.path == path);
                    if let Some((old, state)) = document.and_then(|d| d.races.get_mut(index)) {
                        *old = *view;
                        state.pending = false;
                    }
                }
                Event::Failed { path, message } => {
                    if let Some(document) = self.document.as_mut().filter(|d| d.path == path) {
                        document.races.iter_mut().for_each(|(_, state)| state.pending = false);
                    }
                    self.error = Some(message);
                }
            }
        }
        is_new
    }

    /// Whether the player is looking at the results of this race already.
    fn is_shown(&self, path: &Path) -> bool {
        self.document.as_ref().is_some_and(|d| d.path == path && !d.hidden)
    }

    fn loaded(&mut self, path: PathBuf, live: bool, races: Result<Vec<RaceView>, String>) {
        if self.loading.as_ref() == Some(&path) {
            self.loading = None;
        } else if self.loading.is_some() {
            // The user has asked for another race in the meantime.
            return;
        }
        // A race is saved again when more about it becomes known.
        let live = live && !self.is_shown(&path);
        match races {
            Ok(races) => {
                let races: Vec<_> = races
                    .into_iter()
                    .map(|view| {
                        let state = RaceState::new(&view);
                        (view, state)
                    })
                    .collect();
                self.document = Some(Document {
                    title: path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
                    path,
                    races,
                    selected: 0,
                    hidden: live && self.settings.hide_results,
                });
                self.error = None;
                if !matches!(self.tab, Tab::Results | Tab::Replay | Tab::Graphs) {
                    // Somebody reading the settings is not to be interrupted.
                    if !(live && self.open) {
                        self.tab = Tab::Results;
                    }
                }
                if live {
                    self.notify("Race analysis ready");
                }
            }
            Err(message) => {
                if live {
                    self.notify("The new race could not be read");
                }
                self.error = Some(message);
            }
        }
    }

    fn notify(&mut self, message: &str) {
        if self.settings.notify && !self.open {
            self.notices.push(if self.is_phone() {
                message.to_owned()
            } else {
                format!("{message} - press {}", key_name(self.settings.toggle_key))
            });
        }
    }

    /// Draws the overlay and the window, if they are visible. The pixels per point of the input have to
    /// include the interface size from the settings.
    pub fn show(&mut self, ctx: &Context) {
        if !self.styled {
            // New fonts can only be used from the next frame on.
            theme::install(ctx, self.is_phone());
            self.styled = true;
            ctx.request_repaint();
            return;
        }
        self.icons.begin_frame();
        self.show_hud(ctx);
        if !self.open {
            return;
        }
        let screen = ctx.content_rect();
        let size = (screen.size() - vec2(16.0, 16.0)).min(vec2(1260.0, 960.0)).max(vec2(200.0, 160.0));
        let mut open = true;
        let window = egui::Window::new(RichText::new("Furlong").heading())
            // The game keeps turning its window. Each direction has its own place.
            .id(egui::Id::new(("furlong", screen.width() > screen.height())))
            .open(&mut open)
            .collapsible(false);
        let window = if self.is_phone() {
            // Every bit of the screen is needed.
            window.fixed_rect(screen.shrink(4.0))
        } else {
            window
                .default_size(size)
                .default_pos(screen.center() - size / 2.0)
                .min_size(vec2(300.0, 220.0).min(size))
                .max_size(screen.size() - vec2(4.0, 4.0))
                .constrain_to(screen)
        };
        let window = window.show(ctx, |ui| {
            self.tabs(ui);
            ui.separator();
            self.content(ui);
        });
        self.rect = window.map(|w| w.response.rect);
        if !ctx.text_edit_focused() {
            // Buttons would keep the focus after a click, and with it the keys.
            ctx.memory_mut(|memory| {
                if let Some(id) = memory.focused() {
                    memory.surrender_focus(id);
                }
            });
        }
        self.open &= open;
        self.save_settings();
    }

    fn show_hud(&mut self, ctx: &Context) {
        if self.follows_race() {
            self.hud_shown = Some(Instant::now());
        }
        let arranging = self.hud.arranging;
        // Results that are still covered must not show up here either.
        let opened = self.document.as_ref().filter(|d| !d.hidden);
        let sample = opened.and_then(|d| d.races.get(d.selected)).map(|(view, _)| view);
        self.hud.show(ctx, &mut self.settings.hud, &mut self.icons, sample);
        if arranging && !self.hud.arranging {
            // Back to where the player came from.
            self.open = true;
        }
        if arranging && !ctx.input(|i| i.pointer.any_down()) {
            self.save_settings();
        }
    }

    fn save_settings(&mut self) {
        if self.settings == self.saved {
            return;
        }
        if self.settings.race_folder != self.saved.race_folder {
            self.library.set_folder(self.race_folder());
        }
        if !self.settings.hide_results {
            self.unseen.clear();
        }
        self.save_error = self
            .settings
            .save(&self.folder)
            .err()
            .map(|e| format!("The settings could not be saved: {e}"));
        self.saved = self.settings.clone();
    }

    fn tabs(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            for (tab, name) in Tab::ALL {
                let text = if self.tab == tab { strong(name) } else { muted(name) };
                if ui.selectable_label(self.tab == tab, text).clicked() {
                    self.tab = tab;
                }
            }
            if self.is_busy() {
                ui.add(egui::Spinner::new().size(16.0));
                ui.label(small("Analysing..."));
            }
        });
    }

    fn content(&mut self, ui: &mut Ui) {
        // Keeps the size of the window, however little there is to show.
        ui.set_min_size(ui.available_size());
        if let Some(error) = self.error.clone() {
            theme::panel().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.colored_label(theme::BAD, error);
                if ui.button("Dismiss").clicked() {
                    self.error = None;
                }
            });
        }
        match self.tab {
            Tab::Races => self.races(ui),
            Tab::Settings => self.settings_tab(ui),
            Tab::Results | Tab::Replay | Tab::Graphs => self.race(ui),
        }
    }

    fn race(&mut self, ui: &mut Ui) {
        let Some(document) = &mut self.document else {
            empty(ui, "No race loaded", "Races show up here right after they were run.");
            ui.vertical_centered(|ui| {
                if ui.button("Browse saved races").clicked() {
                    self.tab = Tab::Races;
                }
            });
            return;
        };
        document_header(ui, document);
        if document.hidden {
            empty(ui, "Results are hidden", "So the replay in the game stays exciting.");
            ui.vertical_centered(|ui| {
                if ui.button(strong("Show results")).clicked() {
                    document.hidden = false;
                    self.unseen.remove(&document.path);
                }
                let mut always = !self.settings.hide_results;
                if ui.checkbox(&mut always, "Never hide new results").changed() {
                    self.settings.hide_results = !always;
                }
            });
            return;
        }
        let Some((view, state)) = document.races.get_mut(document.selected) else { return };
        if let Some(course) = race_header(ui, view, state.pending, &mut self.icons) {
            state.pending = true;
            let (path, race) = (document.path.clone(), view.race.clone());
            self.library.analyse(path, document.selected, race, course);
        }
        warnings(ui, view);
        ui.add_space(2.0);
        let scroll = || ScrollArea::vertical().auto_shrink(false);
        match self.tab {
            Tab::Replay => {
                let settings = &mut self.settings.replay;
                scroll().id_salt("replay").show(ui, |ui| {
                    replay::show(ui, view, &mut state.replay, settings, &mut self.icons);
                });
            }
            Tab::Graphs => {
                scroll().id_salt("graphs").show(ui, |ui| {
                    graph::show(ui, view, &mut state.graph, &mut self.settings.graph);
                });
            }
            _ => {
                let row = state.breakdown.and_then(|runner| view.analysis.row(runner));
                if let Some(row) = row {
                    ui.horizontal(|ui| {
                        if ui.button("Back to results").clicked() {
                            state.breakdown = None;
                        }
                        ui.label(breakdown::title(view, row));
                    });
                    scroll().id_salt(("breakdown", row.index)).show(ui, |ui| {
                        breakdown::show(ui, view, row, &mut self.icons);
                    });
                } else {
                    scroll().id_salt("results").show(ui, |ui| {
                        let asked = table::show(ui, view, &mut state.table, &mut self.icons);
                        if asked.is_some() {
                            state.breakdown = asked;
                        }
                    });
                }
            }
        }
    }

    fn races(&mut self, ui: &mut Ui) {
        if let Some(folder) = &self.missing_folder {
            empty(ui, "No saved races found", "This folder does not exist yet:");
            ui.vertical_centered(|ui| {
                ui.label(folder.display().to_string());
                ui.label(muted("It is created with the first race that is saved."));
            });
            return;
        }
        ui.horizontal_wrapped(|ui| {
            let mut categories: Vec<&str> =
                self.entries.iter().map(|e| e.category.as_str()).filter(|c| !c.is_empty()).collect();
            categories.sort_unstable();
            categories.dedup();
            let categories: Vec<String> = categories.into_iter().map(str::to_owned).collect();
            egui::ComboBox::from_id_salt("race-category")
                .selected_text(self.category.as_deref().unwrap_or("All race types"))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.category, None, "All race types");
                    for category in categories {
                        ui.selectable_value(&mut self.category, Some(category.clone()), category);
                    }
                });
            // Phones have no keyboard until one is asked for.
            if !self.is_phone() {
                let search = egui::TextEdit::singleline(&mut self.search);
                ui.add(search.hint_text("Search file names").desired_width(180.0));
            }
        });
        let search = self.search.to_lowercase();
        let shown: Vec<&Entry> = self
            .entries
            .iter()
            .filter(|e| self.category.as_ref().is_none_or(|c| *c == e.category))
            .filter(|e| search.is_empty() || e.name.to_lowercase().contains(&search))
            .collect();
        if shown.is_empty() {
            empty(ui, "No races here", "Finish a race, or change the filter.");
            return;
        }
        ui.label(small(format!("{} races, newest first", thousands(shown.len() as f64))));
        let current = self.document.as_ref().map(|d| d.path.clone());
        let mut chosen = None;
        let height = 40.0;
        let now = SystemTime::now();
        ScrollArea::vertical().auto_shrink(false).id_salt("races").show_rows(
            ui,
            height,
            shown.len(),
            |ui, range| {
                for entry in &shown[range] {
                    let selected = current.as_ref() == Some(&entry.path);
                    let secret = self.unseen.contains(&entry.path);
                    if race_line(ui, entry, height, selected, secret, now) {
                        chosen = Some(entry.path.clone());
                    }
                }
            },
        );
        if let Some(path) = chosen {
            self.unseen.remove(&path);
            self.load(path, false);
        }
    }

    fn folder_settings(&mut self, ui: &mut Ui) {
        ui.label(muted(
            "New races are saved here, and all races in this folder and its subfolders are \
             listed. Leave it empty for the usual folder.",
        ));
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 70.0).max(80.0);
            let hint = self.race_folder().display().to_string();
            let input = egui::TextEdit::singleline(&mut self.folder_input)
                .hint_text(hint)
                .desired_width(width);
            let entered = ui.add(input).lost_focus();
            if ui.button("Apply").clicked() || entered {
                self.settings.race_folder = self.folder_input.trim().to_owned();
            }
        });
    }

    fn settings_tab(&mut self, ui: &mut Ui) {
        ScrollArea::vertical().auto_shrink(false).id_salt("settings").show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(620.0));
            ui.label(strong("Window"));
            if self.is_phone() {
                ui.checkbox(&mut self.settings.button, "Show the round button");
                ui.label(muted(
                    "Tap it to open and close this window, hold it to turn the overlay on or \
                     off, and drag it out of the way. Without it, use the menu of Hachimi Edge.",
                ));
            } else {
                ui.horizontal(|ui| {
                    ui.label("Open and close with");
                    let taken = self.settings.hud.key;
                    key_box(ui, "toggle-key", &mut self.settings.toggle_key, taken);
                });
            }
            ui.horizontal(|ui| {
                ui.label("Size of the interface");
                // Applied on release: the slider would otherwise move away from
                // under the pointer.
                let slider = egui::Slider::new(&mut self.scale_input, UI_SCALE)
                    .step_by(0.05)
                    .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                    .custom_parser(|text| {
                        let percent = text.trim().trim_end_matches('%').trim_end();
                        percent.parse::<f64>().ok().map(|v| v / 100.0)
                    });
                let response = ui.add(slider);
                if !response.dragged() && !response.has_focus() {
                    self.settings.ui_scale =
                        self.scale_input.clamp(*UI_SCALE.start(), *UI_SCALE.end());
                }
                if ui.button("Reset").clicked() {
                    self.scale_input = 1.0;
                    self.settings.ui_scale = 1.0;
                }
            });
            ui.add_space(10.0);
            ui.label(strong("New races"));
            ui.checkbox(&mut self.settings.record, "Record races from the game");
            ui.indent("recording", |ui| {
                ui.add_enabled_ui(self.settings.record, |ui| {
                    ui.checkbox(&mut self.settings.record_career, "Career races, too");
                    let (text, color) = match &self.recorder {
                        Recorder::Starting => ("Waiting for the game to start", theme::MUTED),
                        Recorder::Ready => ("Recording is ready", theme::GOOD),
                        Recorder::Failed(reason) => (reason.as_str(), theme::BAD),
                    };
                    ui.label(RichText::new(text).color(color));
                });
            });
            ui.checkbox(&mut self.settings.auto_load, "Analyse a race as soon as it is saved");
            ui.checkbox(&mut self.settings.hide_results, "Hide results until I ask for them")
                .on_hover_text(
                    "The game knows the result before it shows the race. This keeps it a \
                     surprise. Races opened from the list are always shown.",
                );
            ui.checkbox(&mut self.settings.notify, "Notify me in the game");
            ui.add_space(10.0);
            let taken = self.settings.toggle_key;
            let phone = self.is_phone();
            if hud_settings(ui, &mut self.settings.hud, (!phone).then_some(taken)) {
                self.hud.arranging = true;
                self.open = false;
            }
            ui.add_space(10.0);
            ui.label(strong("Race folder"));
            if self.is_phone() {
                ui.label(muted("New races are saved here:"));
                ui.label(self.race_folder().display().to_string());
            } else {
                self.folder_settings(ui);
            }
            if let Some(error) = &self.save_error {
                ui.colored_label(theme::BAD, error);
            }
            ui.add_space(14.0);
            ui.label(strong("About"));
            ui.label(muted(concat!(
                "Furlong ",
                env!("CARGO_PKG_VERSION"),
                ". A port of the race analysis of hakuraku by ayaliz (MIT licence). Races stay \
                 on this device; nothing is sent anywhere."
            )));
            ui.label(muted("Not affiliated with Cygames, hakuraku, horseACT or Hachimi."));
        });
    }
}

/// Returns whether the player wants to move the panels. `taken` is the key that opens
/// the window, if there are keys.
fn hud_settings(ui: &mut Ui, hud: &mut HudSettings, taken: Option<u16>) -> bool {
    let mut arrange = false;
    ui.label(strong("Overlay during races"));
    if let Some(taken) = taken {
        ui.horizontal(|ui| {
            ui.checkbox(&mut hud.enabled, "Show it. Turn it on and off with");
            key_box(ui, "hud-key", &mut hud.key, taken);
        });
    } else {
        ui.checkbox(&mut hud.enabled, "Show it");
    }
    ui.indent("hud", |ui| {
        ui.add_enabled_ui(hud.enabled, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(muted("Panels"));
                for panel in Panel::ALL {
                    ui.checkbox(hud.shown(panel), panel.name());
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(muted("Standings"));
                for (value, name) in [
                    (&mut hud.hp, "HP"),
                    (&mut hud.speed, "Speed"),
                    (&mut hud.gap, "Gap to the leader"),
                    (&mut hud.skills, "Active skills"),
                ] {
                    ui.checkbox(value, name);
                }
            });
            let percent = |v: f64, _: std::ops::RangeInclusive<usize>| format!("{:.0}%", v * 100.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(muted("Size"));
                let size = egui::Slider::new(&mut hud.size, HUD_SIZE).step_by(0.05);
                ui.add(size.custom_formatter(percent));
                ui.label(muted("Background"));
                let opacity = egui::Slider::new(&mut hud.opacity, 0.0..=1.0).step_by(0.05);
                ui.add(opacity.custom_formatter(percent));
            });
            arrange = ui.button("Move the panels...").clicked();
        });
    });
    arrange
}

/// `taken` is used for something else already.
fn key_box(ui: &mut Ui, id: &str, key: &mut u16, taken: u16) {
    egui::ComboBox::from_id_salt(id).width(100.0).selected_text(key_name(*key)).show_ui(ui, |ui| {
        for (code, name) in KEYS.into_iter().filter(|(code, _)| *code != taken) {
            ui.selectable_value(key, code, name);
        }
    });
}

fn empty(ui: &mut Ui, title: &str, text: &str) {
    ui.add_space((ui.available_height() * 0.18).min(90.0));
    ui.vertical_centered(|ui| {
        ui.label(strong(title).size(18.0));
        ui.label(muted(text));
        ui.add_space(6.0);
    });
}

fn document_header(ui: &mut Ui, document: &mut Document) {
    if document.hidden {
        // The file may be named after the winner.
        ui.label(small("New race"));
    } else {
        ui.add(egui::Label::new(small(&document.title)).truncate())
            .on_hover_text(document.path.display().to_string());
    }
    if document.races.len() < 2 {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        for (i, (view, _)) in document.races.iter().enumerate() {
            // The label contains the score, which would give the result away.
            let label = view.race.label.clone().filter(|_| !document.hidden);
            let name = label.unwrap_or_else(|| format!("Race {}", i + 1));
            if ui.selectable_label(document.selected == i, name).clicked() {
                document.selected = i;
            }
        }
    });
}

/// Course, ground, weather. Returns a course if the user picks another one.
fn race_header(ui: &mut Ui, view: &RaceView, pending: bool, icons: &mut Icons) -> Option<i32> {
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        let current = view.analysis.course;
        let name = view.courses.iter().find(|(id, _)| Some(*id) == current);
        let name = name.map_or_else(
            || format!("Unknown course, {}m", view.analysis.distance),
            |(_, name)| name.clone(),
        );
        ui.add_enabled_ui(!pending, |ui| {
            egui::ComboBox::from_id_salt("course")
                .width(230.0)
                .selected_text(name)
                .show_ui(ui, |ui| {
                    for (id, name) in &view.courses {
                        if ui.selectable_label(Some(*id) == current, name).clicked() {
                            picked = Some(*id);
                        }
                    }
                });
        });
        let (text, color, help) = match view.source {
            Some(CourseSource::Detected) => {
                ("Detected", theme::GOOD, "The course is named in the race data.")
            }
            Some(CourseSource::Guessed) => (
                "Guessed",
                theme::WARNING,
                "The race data does not name the course. This one is taken from the Champions Meeting schedule.",
            ),
            Some(CourseSource::Fallback | CourseSource::Unknown) => (
                "Select the course",
                theme::BAD,
                "The race data does not name the course, and several have this distance. Slopes, corners and all values that depend on them may be wrong until you pick the right one.",
            ),
            None => ("Chosen by you", theme::ACCENT, "You picked this course."),
        };
        crate::details::chip(ui, text, color).on_hover_text(help);

        let details = &view.race.details;
        let ground = details.condition.map(|c| labels::ground_condition(c).to_owned());
        for name in [ground, details.weather.clone(), details.season.clone()].into_iter().flatten() {
            let file = if name == "Autumn" { "fall".to_owned() } else { name.to_lowercase() };
            let icon = format!("track_{file}");
            if icons::exists(&icon) {
                let width = if matches!(name.as_str(), "Firm" | "Good" | "Soft" | "Heavy") {
                    38.0
                } else {
                    22.0
                };
                let size = vec2(width, 22.0);
                let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
                icons.paint(ui.painter(), &icon, rect, Color32::WHITE);
                response.on_hover_text(name);
            } else {
                ui.label(muted(name));
            }
        }
        if let Some(score) = view.race.team_score {
            ui.label(muted(format!("Team score: {}", thousands(score))));
        }
    });
    picked.filter(|id| Some(*id) != view.analysis.course)
}

fn older(version: &str, than: &str) -> bool {
    let parts = |v: &str| -> Vec<u32> {
        v.trim_start_matches('v').split('.').map(|p| p.parse().unwrap_or(0)).collect()
    };
    parts(version) < parts(than)
}

fn warnings(ui: &mut Ui, view: &RaceView) {
    let race = &view.race;
    let mut lines: Vec<String> = Vec::new();
    if race.sim.version > KNOWN_SIM_VERSION {
        lines.push(format!(
            "This replay uses a newer format ({}) than this plugin knows. Some values may be wrong.",
            race.sim.version
        ));
    }
    if race.missing_training_data {
        lines.push(
            "Some training data is missing from this recording. Support cards or inheritance \
             may not be shown."
                .to_owned(),
        );
    }
    if let Some(version) = race.writer_version.as_deref().filter(|v| older(v, HORSEACT_VERSION)) {
        lines.push(format!(
            "This file was recorded with an old version of horseACT ({version}). Some details may be missing."
        ));
    }
    for line in lines {
        ui.label(RichText::new(line).color(theme::WARNING));
    }
}

fn ago(time: SystemTime, now: SystemTime) -> String {
    let seconds = now.duration_since(time).unwrap_or(Duration::ZERO).as_secs();
    let (value, unit) = match seconds {
        0..60 => return "just now".to_owned(),
        60..3600 => (seconds / 60, "minute"),
        3600..86_400 => (seconds / 3600, "hour"),
        _ => (seconds / 86_400, "day"),
    };
    format!("{value} {unit}{} ago", if value == 1 { "" } else { "s" })
}

fn race_line(
    ui: &mut Ui,
    entry: &Entry,
    height: f32,
    selected: bool,
    secret: bool,
    now: SystemTime,
) -> bool {
    let size = vec2(ui.available_width(), height);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let fill = match (selected, response.hovered()) {
        (true, _) => theme::SELECTED,
        (_, true) => theme::HOVER,
        _ => theme::PANEL,
    };
    ui.painter().rect_filled(rect, 5.0, fill);
    let inner = rect.shrink2(vec2(10.0, 4.0));
    let mut line = ui.new_child(
        egui::UiBuilder::new().max_rect(inner).layout(Layout::right_to_left(Align::Center)),
    );
    line.label(small(ago(entry.modified, now)));
    if !entry.category.is_empty() {
        line.label(small(&entry.category));
    }
    line.with_layout(Layout::left_to_right(Align::Center), |ui| {
        // horseACT names files after the winner.
        let name = if secret { "New race (results hidden)" } else { &entry.name };
        ui.add(egui::Label::new(name).truncate());
    });
    if secret {
        return response.clicked();
    }
    response.on_hover_text(entry.path.display().to_string()).clicked()
}

/// For the screenshots in `examples/`.
impl App {
    pub fn set_settings(&mut self, change: impl FnOnce(&mut Settings)) {
        change(&mut self.settings);
        self.scale_input = self.settings.ui_scale;
    }

    pub fn select_race(&mut self, index: usize) {
        if let Some(document) = &mut self.document {
            document.selected = index.min(document.races.len().saturating_sub(1));
        }
    }

    pub fn expand_first_row(&mut self, breakdown: bool) {
        if let Some((view, state)) =
            self.document.as_mut().and_then(|d| d.races.get_mut(d.selected))
        {
            let first = view.analysis.by_finish().first().map(|row| row.index);
            state.table.expanded.extend(first);
            state.breakdown = first.filter(|_| breakdown);
        }
    }

    pub fn arrange_hud(&mut self) {
        self.hud.arranging = true;
    }

    pub fn seek_replay(&mut self, time: f64) {
        if let Some((_, state)) = self.document.as_mut().and_then(|d| d.races.get_mut(d.selected)) {
            state.replay.time = time;
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        assert!(older("1.1.6", "1.1.7") && older("1.0.12", "1.1.7"));
        assert!(!older("1.1.7", "1.1.7") && !older("v1.1.10", "1.1.7"));
    }

    #[test]
    fn ages_are_readable() {
        let now = SystemTime::now();
        let past = |seconds| now - Duration::from_secs(seconds);
        assert_eq!(ago(past(5), now), "just now");
        assert_eq!(ago(past(61), now), "1 minute ago");
        assert_eq!(ago(past(7300), now), "2 hours ago");
        assert_eq!(ago(past(200_000), now), "2 days ago");
    }
}
