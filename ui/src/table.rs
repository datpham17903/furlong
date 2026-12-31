//! The results table.

use std::collections::BTreeSet;

use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, Id, Painter, Rect, Response, Sense, Shape, Stroke,
    Ui,
};
use furlong_core::analysis::HpOutcome;
use furlong_core::db::Database;
use furlong_core::race::Horse;
use furlong_core::table::{HpHit, Row};
use furlong_core::{js_round, labels, skills};

use crate::icons::{self, Icons};
use crate::theme::{self, bold, regular, strong};
use crate::view::RaceView;
use crate::details;

const ROW_HEIGHT: f32 = 46.0;
const HEADER_HEIGHT: f32 = 26.0;
const MARGIN: f32 = 22.0;
const PADDING: f32 = 6.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Finish,
    Number,
    Uma,
    Time,
    Style,
    Delay,
    Spurt,
    Hp,
    Duel,
    Downhill,
    Pace,
    Lane,
    Stats,
}

use Column::*;

impl Column {
    const ALL: [Column; 13] = [
        Finish, Number, Uma, Time, Style, Delay, Spurt, Hp, Duel, Downhill, Pace, Lane, Stats,
    ];
    /// What to give up first when the window is narrow. The details below a
    /// row always show the hidden values.
    const DROP_ORDER: [Column; 10] =
        [Downhill, Pace, Duel, Lane, Delay, Stats, Number, Style, Time, Hp];

    pub fn title(self) -> &'static str {
        match self {
            Finish => "Finish",
            Number => "No.",
            Uma => "Uma",
            Time => "Time",
            Style => "Style/Mood",
            Delay => "Delay",
            Spurt => "Last spurt",
            Hp => "HP result",
            Duel => "Duel",
            Downhill => "Downhill",
            Pace => "Pace",
            Lane => "WT",
            Stats => "Stats",
        }
    }

    fn width(self) -> f32 {
        match self {
            Finish => 48.0,
            Number => 36.0,
            Uma => 180.0,
            Time => 78.0,
            Style => 84.0,
            Delay => 70.0,
            Spurt => 146.0,
            Hp => 116.0,
            Duel => 48.0,
            Downhill => 100.0,
            Pace => 48.0,
            Lane => 60.0,
            Stats => 176.0,
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Finish => "Finishing order",
            Number => "Runner number in the replay data",
            Uma => "Rating, trainee and trainer",
            Time => "Finish time and gap to the previous finisher at the line. Uses actual simulation time rather than the inaccurate in-game time.",
            Style => "Running style and mood",
            Delay => "Ingame, a start delay of 80ms or worse is marked as a late start. However, here any start slower than 66ms is considered late since the most devastating effect of high start delay is the loss of 1 frame of acceleration which happens at that value.",
            Spurt => "If an uma performed a full last spurt, you should see a spurt delay < 3m as well as an observed speed matching the theoretical speed.",
            Hp => "Remaining HP at finish, or missing HP if the uma ran out early.",
            Duel => "Time this uma spent dueling.",
            Downhill => "Time this uma spent in downhill mode.",
            Pace => "Time this uma spent in Pace Up, Pace Up EX, Speed Up, or Overtake modes, and Pace Down mode.",
            Lane => "Distance lost to the world transform from lane changes and outside lanes on corners.",
            Stats => "The sixth value is total SP in terms of learned skills, using costs without any hint levels.",
        }
    }

    fn sort_key(self, view: &RaceView, row: &Row) -> f64 {
        let result = &view.race.sim.results[row.index];
        let horse = view.race.horse(row.index);
        match self {
            Finish | Time => f64::from(row.finish_order),
            Number => row.index as f64,
            Uma => -horse.map_or(0.0, |h| h.rank_score),
            Style => horse.map_or(0.0, |h| f64::from(h.running_style * 10 - h.mood)),
            Delay => result.start_delay,
            Spurt if result.last_spurt_start < 0.0 => f64::MAX,
            Spurt => result.last_spurt_start,
            Hp => match row.hp_outcome {
                Some(HpOutcome::Survived { hp, .. }) => -hp,
                Some(HpOutcome::Died { deficit, .. }) => deficit,
                None => f64::MAX,
            },
            Duel => -row.dueling_time,
            Downhill => -row.downhill_time,
            Pace => -row.pace_up_time,
            Lane => row.lane_loss.unwrap_or(f64::MAX),
            Stats => -horse.map_or(0.0, total_stats),
        }
    }
}

fn total_stats(horse: &Horse) -> f64 {
    let s = &horse.stats;
    s.speed + s.stamina + s.power + s.guts + s.wisdom
}

/// Columns that fit into `width`, with the space each one gets.
fn layout(width: f32) -> Vec<(Column, f32)> {
    let mut columns = Column::ALL.to_vec();
    let needed = |columns: &[Column]| MARGIN + columns.iter().map(|c| c.width()).sum::<f32>();
    for dropped in Column::DROP_ORDER {
        if needed(&columns) <= width {
            break;
        }
        columns.retain(|c| *c != dropped);
    }
    // The name gets what is left, but not so much that rows become hard to follow.
    let spare = (width - needed(&columns)).max(0.0);
    let to_name = spare.min(170.0);
    let each = (spare - to_name) / columns.len() as f32;
    let share = |c: Column| c.width() + each + if c == Uma { to_name } else { 0.0 };
    columns.into_iter().map(|c| (c, share(c))).collect()
}

#[derive(Default)]
pub struct State {
    pub expanded: BTreeSet<usize>,
    sort: Option<(Column, bool)>,
}

impl State {
    fn rows<'a>(&self, view: &'a RaceView) -> Vec<&'a Row> {
        let mut rows = view.analysis.by_finish();
        if let Some((column, reversed)) = self.sort {
            rows.sort_by(|a, b| column.sort_key(view, a).total_cmp(&column.sort_key(view, b)));
            if reversed {
                rows.reverse();
            }
        }
        rows
    }
}

/// Draws the table. Returns the runner whose skill breakdown was asked for.
pub fn show(ui: &mut Ui, view: &RaceView, state: &mut State, icons: &mut Icons) -> Option<usize> {
    let columns = layout(ui.available_width());
    let losses = view.analysis.rows.iter().filter_map(|r| r.lane_loss);
    let range = losses.fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
    let mut breakdown = None;

    ui.spacing_mut().item_spacing.y = 0.0;
    header(ui, &columns, state);
    for (at, row) in state.rows(view).into_iter().enumerate() {
        let size = vec2(ui.available_width(), ROW_HEIGHT);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        if response.clicked() && !state.expanded.remove(&row.index) {
            state.expanded.insert(row.index);
        }
        let open = state.expanded.contains(&row.index);
        if ui.is_rect_visible(rect) {
            let fill = if response.contains_pointer() || open {
                theme::RAISED
            } else if at % 2 == 0 {
                theme::PANEL
            } else {
                theme::BACKGROUND
            };
            ui.painter().rect_filled(rect, 0.0, fill);
            if view.race.player == Some(row.index) {
                let stripe = Rect::from_min_size(rect.min, vec2(3.0, rect.height()));
                ui.painter().rect_filled(stripe, 0.0, theme::ACCENT);
            }
            chevron(ui.painter(), pos2(rect.left() + 12.0, rect.center().y), open);
            let mut x = rect.left() + MARGIN;
            for &(column, width) in &columns {
                let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(width, rect.height()));
                Cell { ui, view, row, icons, rect: cell.shrink2(vec2(PADDING, 0.0)), range }
                    .show(column);
                x += width;
            }
        }
        if open {
            let shown: Vec<Column> = columns.iter().map(|c| c.0).collect();
            if details::show(ui, view, row, &shown, icons) {
                breakdown = Some(row.index);
            }
        }
    }
    breakdown
}

fn chevron(painter: &Painter, at: egui::Pos2, open: bool) {
    let points = if open {
        [vec2(-4.0, -2.5), vec2(4.0, -2.5), vec2(0.0, 3.0)]
    } else {
        [vec2(-2.5, -4.0), vec2(3.0, 0.0), vec2(-2.5, 4.0)]
    };
    let points = points.map(|p| at + p).to_vec();
    painter.add(Shape::convex_polygon(points, theme::MUTED, Stroke::NONE));
}

fn header(ui: &mut Ui, columns: &[(Column, f32)], state: &mut State) {
    let size = vec2(ui.available_width(), HEADER_HEIGHT);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, theme::RAISED);
    let mut x = rect.left() + MARGIN;
    for &(column, width) in columns {
        let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(width, rect.height()));
        x += width;
        let response = ui
            .interact(cell, Id::new(("table-header", column.title())), Sense::click())
            .on_hover_ui(|ui| {
                ui.label(column.help());
                ui.label(theme::small("Click to sort."));
            });
        if response.clicked() {
            state.sort = match state.sort {
                Some((current, false)) if current == column => Some((column, true)),
                Some((current, true)) if current == column => None,
                _ => Some((column, false)),
            };
        }
        let color = if response.hovered() { theme::TEXT } else { theme::MUTED };
        let at = pos2(cell.left() + PADDING, cell.center().y);
        let text = theme::text(
            ui.painter(),
            at,
            Align2::LEFT_CENTER,
            column.title(),
            bold(12.0),
            color,
        );
        if let Some((_, reversed)) = state.sort.filter(|(current, _)| *current == column) {
            let center = pos2(text.right() + 8.0, cell.center().y);
            let tip = if reversed { 3.5 } else { -3.5 };
            let points = [vec2(-3.5, -tip / 2.0), vec2(3.5, -tip / 2.0), vec2(0.0, tip)];
            let points = points.map(|p| center + p).to_vec();
            ui.painter().add(Shape::convex_polygon(points, theme::ACCENT, Stroke::NONE));
        }
    }
}

struct Cell<'a, 'u> {
    ui: &'a mut Ui,
    view: &'u RaceView,
    row: &'u Row,
    icons: &'a mut Icons,
    rect: Rect,
    /// Lowest and highest lane loss of the race.
    range: (f64, f64),
}

impl Cell<'_, '_> {
    fn painter(&self) -> Painter {
        self.ui.painter().with_clip_rect(self.rect.intersect(self.ui.clip_rect()))
    }

    fn line(&self, y: f32, text: impl AsRef<str>, size: f32, color: Color32, heavy: bool) -> Rect {
        let font = if heavy { bold(size) } else { regular(size) };
        let at = pos2(self.rect.left(), self.rect.center().y + y);
        theme::clipped_text(
            &self.painter(),
            at,
            Align2::LEFT_CENTER,
            text.as_ref(),
            font,
            color,
            self.rect.width(),
        )
    }

    fn one(&self, text: impl AsRef<str>, color: Color32) {
        self.line(0.0, text, 13.5, color, false);
    }

    fn two(&self, first: (String, Color32), second: (String, Color32)) {
        self.line(-8.5, first.0, 13.5, first.1, false);
        self.line(8.5, second.0, 12.0, second.1, false);
    }

    fn hover(&self, name: &str, rect: Rect) -> Response {
        self.ui.interact(rect, Id::new(("table-cell", name, self.row.index)), Sense::hover())
    }

    fn show(mut self, column: Column) {
        let (view, row) = (self.view, self.row);
        let horse = view.race.horse(row.index);
        match column {
            Finish => {
                let text = row.finish_order.to_string();
                self.line(0.0, text, 18.0, theme::finish(row.finish_order), true);
            }
            Number => self.one((row.index + 1).to_string(), theme::MUTED),
            Uma => {
                if let Some(horse) = horse {
                    self.uma(horse);
                }
            }
            Time => {
                let time = labels::time(view.race.sim.results[row.index].finish_time_raw);
                match row.gap_to_previous.filter(|gap| *gap > 0.0) {
                    Some(gap) => {
                        self.two((time, theme::TEXT), (format!("+{gap:.1}m"), theme::MUTED));
                    }
                    None => self.one(time, theme::TEXT),
                }
            }
            Style => {
                if let Some(horse) = horse {
                    self.style_and_mood(horse);
                }
            }
            Delay => {
                let delay = view.race.sim.results[row.index].start_delay;
                let state = if row.late_start {
                    ("Late".to_owned(), theme::BAD)
                } else {
                    ("Normal".to_owned(), theme::GOOD)
                };
                self.two((format!("{:.1}ms", delay * 1000.0), theme::TEXT), state);
            }
            Spurt => self.spurt(),
            Hp => match hp_result(row) {
                Some((first, second, color)) => self.two((first, color), (second, theme::MUTED)),
                None => self.one("-", theme::MUTED),
            },
            Duel => match duel(row) {
                Some(text) => self.one(text, theme::TEXT),
                None => self.one("-", theme::MUTED),
            },
            Downhill => match downhill(row) {
                Some((total, split)) => self.two((total, theme::TEXT), (split, theme::MUTED)),
                None => self.one("-", theme::MUTED),
            },
            Pace => match pace(row) {
                (Some(up), Some(down)) => {
                    self.two((format!("⬆{up}s"), theme::GOOD), (format!("⬇{down}s"), theme::BAD));
                }
                (Some(up), None) => self.one(format!("⬆{up}s"), theme::GOOD),
                (None, Some(down)) => self.one(format!("⬇{down}s"), theme::BAD),
                (None, None) => self.one("-", theme::MUTED),
            },
            Lane => match row.lane_loss {
                Some(loss) => {
                    let (low, high) = self.range;
                    let amount = if high > low { (loss - low) / (high - low) } else { 0.5 };
                    let color = theme::mix(theme::GOOD, theme::BAD, amount as f32);
                    self.one(format!("-{loss:.2}m"), color);
                }
                None => self.one("-", theme::MUTED),
            },
            Stats => {
                if let Some(horse) = horse {
                    let at = pos2(self.rect.left(), self.rect.top() + 4.0);
                    let area = Rect::from_min_size(at, vec2(self.rect.width(), ROW_HEIGHT - 8.0));
                    stats(self.ui, area, horse, row, self.icons);
                }
            }
        }
    }

    fn uma(&mut self, horse: &Horse) {
        let row = self.row;
        let center = self.rect.center().y;
        let painter = self.painter();
        let rank = Rect::from_center_size(pos2(self.rect.left() + 12.0, center), vec2(24.0, 27.0));
        let rank_id = Database::global().rank_id(horse.rank_score);
        self.icons.paint(&painter, &icons::rank(rank_id), rank, Color32::WHITE);
        let face = Rect::from_center_size(pos2(rank.right() + 22.0, center), vec2(38.0, 38.0));
        let team = theme::team(horse);
        painter.circle_filled(face.center(), 18.0, theme::alpha(team, 0.45));
        let portrait = icons::portrait(horse.card_id, horse.chara_id);
        self.icons.paint(&painter, &portrait, face, Color32::WHITE);

        let left = face.right() + 6.0;
        let width = self.rect.right() - left;
        let name = horse.display_name();
        let sub = horse.sub_label();
        let y = if sub.is_some() { center - 8.0 } else { center };
        let color = theme::TEXT;
        let at = pos2(left, y);
        theme::clipped_text(&painter, at, Align2::LEFT_CENTER, name, bold(13.5), color, width);
        if let Some(sub) = &sub {
            let at = pos2(left, center + 8.5);
            let muted = theme::MUTED;
            theme::clipped_text(&painter, at, Align2::LEFT_CENTER, sub, regular(12.0), muted, width);
        }
        self.hover("uma", self.rect).on_hover_ui(|ui| {
            ui.label(strong(name));
            if let Some(card) = Database::global().cards.get(&horse.card_id) {
                ui.label(card);
            }
            if let Some(sub) = sub {
                ui.label(theme::muted(sub));
            }
            ui.label(format!("Rating {}", furlong_core::json::thousands(horse.rank_score)));
            if self.view.race.player == Some(row.index) {
                ui.label(egui::RichText::new("Your uma").color(theme::ACCENT));
            }
        });
    }

    fn style_and_mood(&mut self, horse: &Horse) {
        let painter = self.painter();
        let center = self.rect.center().y;
        let style = Rect::from_center_size(pos2(self.rect.left() + 13.0, center), vec2(26.0, 26.0));
        self.icons.paint(&painter, icons::style(horse.strategy()), style, Color32::WHITE);
        let mood = style.translate(vec2(31.0, 0.0));
        self.icons.paint(&painter, icons::mood(horse.mood), mood, Color32::WHITE);
        self.hover("style", style).on_hover_text(style_name(horse, self.row));
        self.hover("mood", mood).on_hover_text(labels::mood(horse.mood));
    }

    fn spurt(&mut self) {
        let row = self.row;
        let spurt = Spurt::new(self.view, row);
        match &spurt.delay {
            None => self.one("No spurt", theme::BAD),
            Some(delay) => {
                let label = self.line(-8.5, "Delay: ", 12.5, theme::MUTED, false);
                let painter = self.painter();
                let at = pos2(label.right() + 2.0, label.center().y);
                let color = theme::spurt_delay(*delay);
                let text = format!("{delay:.1}m");
                theme::text(&painter, at, Align2::LEFT_CENTER, text, regular(13.5), color);
                if row.observed.speed != 0.0 && row.spurt_target != 0.0 {
                    let label = self.line(8.5, "Speed: ", 12.5, theme::MUTED, false);
                    let at = pos2(label.right() + 2.0, label.center().y);
                    let color = if spurt.reached() { theme::GOOD } else { theme::BAD };
                    let text = spurt.speed_text(row);
                    theme::text(&painter, at, Align2::LEFT_CENTER, text, regular(12.5), color);
                }
                if !spurt.issues.is_empty() {
                    let at = pos2(self.rect.right() - 9.0, self.rect.center().y - 9.0);
                    let icon = Rect::from_center_size(at, vec2(17.0, 17.0));
                    self.icons.paint(&painter, "blocked", icon, Color32::WHITE);
                }
            }
        }
        self.hover("spurt", self.rect).on_hover_ui(|ui| spurt_details(ui, self.view, row));
    }
}

pub fn style_name(horse: &Horse, row: &Row) -> String {
    let style = labels::running_style(horse.strategy());
    if row.runaway { format!("{style} (Runaway)") } else { style.to_owned() }
}

/// Seconds in a mode, the way the site rounds them.
fn mode_seconds(seconds: f64) -> f64 {
    js_round(seconds * 15.0 / 16.0)
}

pub fn duel(row: &Row) -> Option<String> {
    (row.dueling_time >= 0.01).then(|| format!("{:.1}s", row.dueling_time))
}

pub fn downhill(row: &Row) -> Option<(String, String)> {
    if row.downhill_time < 0.01 {
        return None;
    }
    let (before, late) = (row.downhill_before_late, row.downhill_late.max(0.0));
    let split = if before < 0.005 && late < 0.005 {
        String::new()
    } else if late >= 0.005 {
        format!("{}s pre / {}s late", mode_seconds(before), mode_seconds(late))
    } else {
        format!("{}s pre-late", mode_seconds(before))
    };
    Some((format!("{}s", mode_seconds(row.downhill_time)), split))
}

/// Seconds spent speeding up and slowing down to keep position.
pub fn pace(row: &Row) -> (Option<f64>, Option<f64>) {
    let shown = |seconds: f64| (seconds >= 0.01).then(|| mode_seconds(seconds));
    (shown(row.pace_up_time), shown(row.pace_down_time))
}

pub fn hp_result(row: &Row) -> Option<(String, String, Color32)> {
    let outcome = row.hp_outcome?;
    let percent = |hp: f64| hp / outcome.start_hp().max(1.0) * 100.0;
    Some(match outcome {
        HpOutcome::Died { distance, deficit, .. } => (
            format!("Died (-{distance:.0}m)"),
            format!("-{deficit:.0} HP ({:.1}%)", percent(deficit)),
            theme::BAD,
        ),
        HpOutcome::Survived { hp, .. } => (
            "Survived".to_owned(),
            format!("{} HP ({:.1}%)", js_round(hp), percent(hp)),
            theme::GOOD,
        ),
    })
}

/// The six numbers of the stats column in two rows of three.
pub fn stats(ui: &mut Ui, rect: Rect, horse: &Horse, row: &Row, icons: &mut Icons) {
    let s = &horse.stats;
    let values = [
        ("speed", "Speed", s.speed),
        ("stamina", "Stamina", s.stamina),
        ("wit", "Wit", s.wisdom),
        ("power", "Power", s.power),
        ("guts", "Guts", s.guts),
        ("hint", "Skill points", f64::from(row.skill_points)),
    ];
    let (width, height) = (rect.width() / 3.0, rect.height() / 2.0);
    for (i, (icon, name, value)) in values.into_iter().enumerate() {
        let at = rect.min + vec2((i % 3) as f32 * width, (i / 3) as f32 * height);
        let cell = Rect::from_min_size(at, vec2(width, height));
        let center = pos2(cell.left() + 8.0, cell.center().y);
        let area = Rect::from_center_size(center, vec2(16.0, 16.0));
        icons.paint(ui.painter(), icon, area, Color32::WHITE);
        let at = pos2(area.right() + 4.0, cell.center().y);
        let text = format!("{value:.0}");
        theme::text(ui.painter(), at, Align2::LEFT_CENTER, text, regular(13.0), theme::TEXT);
        let id = ui.id().with(("stat", name, horse.index));
        let response = ui.interact(cell, id, Sense::hover());
        if icon == "hint" {
            response.on_hover_ui(|ui| skill_point_details(ui, horse));
        } else {
            response.on_hover_text(name);
        }
    }
}

fn skill_point_details(ui: &mut Ui, horse: &Horse) {
    ui.label(strong("Skill points without hints"));
    for skill in &horse.skills {
        let costs = skills::point_cost(skill.id);
        if !costs.is_empty() {
            let costs: Vec<String> = costs.iter().map(i32::to_string).collect();
            let name = Database::global().skill_name(skill.id);
            ui.label(format!("{name}: {}", costs.join("+")));
        }
    }
}

/// What the last spurt cell shows.
pub struct Spurt {
    /// Metres after the start of the late race; `None` without a last spurt.
    pub delay: Option<f64>,
    difference: f64,
    pub issues: Vec<String>,
}

impl Spurt {
    pub fn new(view: &RaceView, row: &Row) -> Self {
        let late = view.analysis.distance * 2.0 / 3.0;
        let start = view.race.sim.results[row.index].last_spurt_start;
        let mut issues = Vec::new();
        let recoveries = row.late_recoveries(late);
        if !recoveries.is_empty() {
            let names: Vec<&str> = recoveries.iter().map(|a| a.name.as_str()).collect();
            issues.push(format!(
                "Last spurt speed may have been reduced prior to the activation of {} in the late-race.",
                names.join(", ")
            ));
        }
        if row.may_hide_reduced_spurt() {
            issues.push(
                "Spare HP at 2/3 was under 10, so a reduced spurt may be masked by dueling speed \
                 even though observed speed looks higher than expected."
                    .to_owned(),
            );
        }
        Self {
            delay: (start > 0.0).then_some(start - late),
            difference: row.speed_difference(),
            issues,
        }
    }

    pub fn reached(&self) -> bool {
        self.difference >= -0.05
    }

    pub fn speed_text(&self, row: &Row) -> String {
        let speed = Row::shown_speed(row.observed.speed);
        if self.difference.abs() >= 0.05 {
            format!("{speed:.2} ({:+.2})", self.difference)
        } else {
            format!("{speed:.2}")
        }
    }
}

/// Everything known about a runner's last spurt; shown as a tooltip and in the
/// row's details.
pub fn spurt_details(ui: &mut Ui, view: &RaceView, row: &Row) {
    let spurt = Spurt::new(view, row);
    ui.spacing_mut().item_spacing.y = 3.0;
    if spurt.delay.is_some() {
        if row.observed.speed != 0.0 {
            ui.label(format!(
                "Observed spurt speed: {:.2} m/s [{:.2}s]",
                Row::shown_speed(row.observed.speed),
                row.observed.time
            ));
        }
        if row.spurt_target != 0.0 {
            let speed = Row::shown_speed(row.spurt_target);
            ui.label(format!("Calculated spurt speed: {speed:.2} m/s"));
        }
        let start_hp = view.race.sim.start_hp(row.index).map_or(0.0, f64::from);
        if let Some(hp) = row.hp_at_late_start {
            let percent = if start_hp > 0.0 {
                format!(" ({:.1}%)", hp / start_hp * 100.0)
            } else {
                String::new()
            };
            ui.label(format!("HP at 2/3: {}{percent}", js_round(hp)));
        }
        if let Some(required) = row.required_hp {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.label(format!("Required HP: {}", js_round(required)));
                if let Some(spare) = row.spare_hp() {
                    let color = if spare >= 0.0 { theme::GOOD } else { theme::BAD };
                    ui.colored_label(color, format!("({:+})", js_round(spare)));
                }
            });
        }
    } else {
        ui.colored_label(theme::BAD, "No last spurt");
    }
    hp_loss(ui, view, &row.hp_hits);
    if row.rushed_duration > 0.0 {
        let frenzied = row.rushed.iter().any(|span| span.name.contains("Frenzied"));
        let suffix = if frenzied { " (Frenzied)" } else { "" };
        ui.label(strong(format!("Rushed duration: {:.2}s{suffix}", row.rushed_duration)));
    }
    for issue in &spurt.issues {
        ui.label(strong("Potential spurt issue").color(theme::WARNING));
        ui.label(issue);
    }
}

fn hp_loss(ui: &mut Ui, view: &RaceView, hits: &[HpHit]) {
    if hits.is_empty() {
        return;
    }
    let total = |late: Option<bool>| -> f64 {
        hits.iter().filter(|h| late.is_none_or(|l| h.late_race == l)).map(|h| h.hp).sum()
    };
    ui.label(strong(format!("HP loss from skills: {:.1}", total(None))));
    for (late, title) in [(false, "Pre-late race"), (true, "Late race")] {
        let group: Vec<&HpHit> = hits.iter().filter(|h| h.late_race == late).collect();
        if group.is_empty() {
            continue;
        }
        ui.label(theme::muted(format!("{title}: {:.1} HP", total(Some(late)))));
        for hit in group {
            let name = Database::global().skill_name(hit.skill);
            let by = if hit.self_cost {
                String::new()
            } else {
                format!(" by {}", view.names[hit.caster])
            };
            ui.label(format!("  {name}{by}: {:.1} HP ({:.1}%)", hit.hp, hit.ratio * 100.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_windows_keep_the_important_columns() {
        // From a phone to a large monitor. Nothing may be cut off.
        for width in [420.0, 456.0, 520.0, 700.0, 1000.0, 1400.0] {
            let columns = layout(width);
            let used = MARGIN + columns.iter().map(|c| c.1).sum::<f32>();
            assert!(used <= width + 0.5, "{width}: {used}");
            let has = |column| columns.iter().any(|c| c.0 == column);
            assert!(has(Finish) && has(Uma) && has(Spurt), "{width}");
            assert_eq!(has(Hp), width >= 520.0, "{width}");
        }
        // Room for everything in the default window.
        assert_eq!(layout(1240.0).len(), Column::ALL.len());
    }
}
