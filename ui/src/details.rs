//! The part that unfolds below a row of the results table.

use std::collections::BTreeMap;

use egui::{vec2, Align, Color32, Frame, Layout, Margin, Response, Sense, Ui};
use furlong_core::db::Database;
use furlong_core::gamedata::GameData;
use furlong_core::lottery::{Outcome, SkillRoll};
use furlong_core::race::{CharaSkill, Horse, Parent};
use furlong_core::table::Row;
use furlong_core::{labels, physics};

use crate::icons::{self, Icons};
use crate::table::{self, Column};
use crate::theme::{self, muted, small, strong};
use crate::view::RaceView;

/// Restraint: may keep a runner from getting rushed.
const RESTRAINT: i32 = 202_161;

/// Draws the details. Returns whether the skill breakdown was asked for.
pub fn show(
    ui: &mut Ui,
    view: &RaceView,
    row: &Row,
    visible: &[Column],
    icons: &mut Icons,
) -> bool {
    let Some(horse) = view.race.horse(row.index) else { return false };
    let mut breakdown = false;
    Frame::new().fill(theme::RAISED).inner_margin(Margin::symmetric(10, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = vec2(10.0, 8.0);
        ui.push_id(("details", row.index), |ui| {
            let has_parents = !horse.parents.is_empty();
            if ui.available_width() > 720.0 {
                ui.columns(if has_parents { 3 } else { 2 }, |columns| {
                    breakdown = skills(&mut columns[0], view, row, horse, icons);
                    numbers(&mut columns[1], view, row, horse, visible, icons);
                    training(&mut columns[1], view, horse);
                    if has_parents {
                        parents(&mut columns[2], horse, icons);
                    }
                });
            } else {
                numbers(ui, view, row, horse, visible, icons);
                breakdown = skills(ui, view, row, horse, icons);
                training(ui, view, horse);
                if has_parents {
                    parents(ui, horse, icons);
                }
            }
        });
    });
    breakdown
}

fn section(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui)) {
    theme::panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;
        // Columns are justified, which would stretch the text.
        ui.with_layout(Layout::top_down(Align::Min), |ui| {
            ui.label(strong(title));
            content(ui);
        });
    });
}

/// Values of columns that did not fit into the table.
fn numbers(
    ui: &mut Ui,
    view: &RaceView,
    row: &Row,
    horse: &Horse,
    visible: &[Column],
    icons: &mut Icons,
) {
    section(ui, "Last spurt", |ui| table::spurt_details(ui, view, row));
    let hidden = |column| !visible.contains(&column);
    let result = &view.race.sim.results[row.index];
    let mut lines: Vec<(&str, String)> = Vec::new();
    if hidden(Column::Time) {
        lines.push(("Time", labels::time(result.finish_time_raw)));
        if let Some(gap) = row.gap_to_previous {
            lines.push(("Gap to previous", format!("+{gap:.1}m")));
        }
    }
    if hidden(Column::Number) {
        lines.push(("No.", (row.index + 1).to_string()));
    }
    if hidden(Column::Style) {
        lines.push(("Style", table::style_name(horse, row)));
        lines.push(("Mood", labels::mood(horse.mood).to_owned()));
    }
    if hidden(Column::Delay) {
        let state = if row.late_start { "Late" } else { "Normal" };
        lines.push(("Start delay", format!("{:.1}ms ({state})", result.start_delay * 1000.0)));
    }
    if hidden(Column::Hp) {
        let text = table::hp_result(row).map(|(outcome, hp, _)| format!("{outcome}, {hp}"));
        lines.push(("HP result", text.unwrap_or("-".into())));
    }
    if hidden(Column::Duel) {
        lines.push(("Dueling", table::duel(row).unwrap_or("-".into())));
    }
    if hidden(Column::Downhill) {
        let text = table::downhill(row).map(|(total, split)| format!("{total} ({split})"));
        lines.push(("Downhill mode", text.unwrap_or("-".into())));
    }
    if hidden(Column::Pace) {
        let text = match table::pace(row) {
            (None, None) => "-".to_owned(),
            (up, down) => {
                let up = up.map(|s| format!("⬆{s}s"));
                let down = down.map(|s| format!("⬇{s}s"));
                [up, down].into_iter().flatten().collect::<Vec<_>>().join(" ")
            }
        };
        lines.push(("Pace up / down", text));
    }
    if hidden(Column::Lane) {
        let text = row.lane_loss.map(|loss| format!("-{loss:.2}m"));
        lines.push(("Lost to lanes (WT)", text.unwrap_or("-".into())));
    }
    let hidden_stats = hidden(Column::Stats);
    if lines.is_empty() && !hidden_stats {
        return;
    }
    section(ui, "Race", |ui| {
        egui::Grid::new("race-values").num_columns(2).spacing(vec2(16.0, 3.0)).show(ui, |ui| {
            for (name, value) in lines {
                ui.label(muted(name));
                ui.label(value);
                ui.end_row();
            }
        });
        if hidden_stats {
            let size = vec2(ui.available_width().min(260.0), 42.0);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            table::stats(ui, rect, horse, row, icons);
        }
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Activated,
    FailedWit,
    FailedCondition,
    NotActivated,
}

impl Group {
    fn of(row: &Row, skill: i32, roll: Option<&SkillRoll>) -> Self {
        if row.activation_counts.contains_key(&skill) {
            return Group::Activated;
        }
        match roll {
            Some(r) if r.outcome == Outcome::Failed && !r.retriggered => Group::FailedWit,
            Some(r)
                if matches!(
                    r.outcome,
                    Outcome::WonNotTriggered | Outcome::GuaranteedNotTriggered
                ) =>
            {
                Group::FailedCondition
            }
            _ => Group::NotActivated,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Group::Activated => "Activated",
            Group::FailedWit => "Failed wit check",
            Group::FailedCondition => "Failed condition",
            Group::NotActivated => "Not activated",
        }
    }
}

struct Badge {
    label: String,
    color: Color32,
    help: Option<String>,
}

fn badge(row: &Row, skill: i32, roll: Option<&SkillRoll>) -> Badge {
    if let Some(&count) = row.activation_counts.get(&skill) {
        let gold = Database::global().skills.get(&skill).is_some_and(|s| s.rarity == 2);
        return if count > 1 {
            Badge { label: format!("{count}x Used"), color: theme::ACCENT, help: None }
        } else if gold && roll.is_some_and(|r| r.triggered_by_564) {
            let help = "Activated by 564 Escapades.".to_owned();
            Badge { label: "564".into(), color: theme::GOLD, help: Some(help) }
        } else {
            Badge { label: "Used".into(), color: theme::GOOD, help: None }
        };
    }
    let percent = |v: Option<f64>| v.map_or("?".into(), |v| format!("{v:.1}%"));
    let odds = |r: &SkillRoll| {
        format!("Roll {} vs activation chance {}", percent(r.roll), percent(Some(r.chance)))
    };
    let help = match roll {
        Some(r) if r.outcome == Outcome::Failed && !r.retriggered => {
            format!("Failed wit check. {}.", odds(r))
        }
        Some(r) if r.outcome == Outcome::WonNotTriggered => format!(
            "Passed wit check. {}, but the activation condition was not met.",
            odds(r)
        ),
        Some(r) if r.outcome == Outcome::GuaranteedNotTriggered => {
            "The activation condition was not met.".to_owned()
        }
        _ => "Skill did not activate.".to_owned(),
    };
    Badge { label: "Missed".into(), color: theme::BAD, help: Some(help) }
}

fn skills(ui: &mut Ui, view: &RaceView, row: &Row, horse: &Horse, icons: &mut Icons) -> bool {
    let rolls = view.analysis.lottery.as_ref().and_then(|l| l.skills.get(row.index));
    let roll = |id: i32| rolls.and_then(|rolls| rolls.get(&id));
    let mut groups: BTreeMap<Group, Vec<&CharaSkill>> = BTreeMap::new();
    for skill in &horse.skills {
        groups.entry(Group::of(row, skill.id, roll(skill.id))).or_default().push(skill);
    }
    let icon_id = |id: i32| Database::global().skills.get(&id).map_or(0, |s| s.icon_id);
    let mut clicked = false;
    theme::panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.horizontal(|ui| {
            ui.label(strong(format!("Skills ({})", horse.skills.len())));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                clicked = ui.button("Activation breakdown").clicked();
            });
        });
        for (group, mut skills) in groups {
            skills.sort_by_key(|s| (icon_id(s.id), s.id));
            ui.add_space(3.0);
            ui.label(small(group.title()));
            for skill in skills {
                let badge = badge(row, skill.id, roll(skill.id));
                skill_line(ui, view, row, skill.id, icon_id(skill.id), badge, icons);
            }
        }
    });
    clicked
}

fn skill_line(
    ui: &mut Ui,
    view: &RaceView,
    row: &Row,
    skill: i32,
    icon: i32,
    badge: Badge,
    icons: &mut Icons,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        icons.show(ui, &icons::skill(icon), 22.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let response = chip(ui, &badge.label, badge.color);
            if let Some(help) = badge.help {
                response.on_hover_text(help);
            }
            if let Some(targets) = row.spurt_impacts.get(&skill) {
                let mut targets: Vec<usize> = targets.iter().map(|t| t.0).collect();
                targets.sort_unstable();
                targets.dedup();
                icons.show(ui, "blocked", 18.0).on_hover_ui(|ui| {
                    for target in targets {
                        let name = &view.names[target];
                        ui.label(format!("This debuff affected the last spurt of {name}."));
                    }
                });
            }
            if skill == RESTRAINT && row.restraint_worked {
                icons
                    .show(ui, "blocked", 18.0)
                    .on_hover_text("This skill prevented this uma from becoming Rushed.");
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let name = Database::global().skill_name(skill);
                ui.add(egui::Label::new(&name).truncate()).on_hover_text(name);
            });
        });
    });
}

pub fn chip(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), theme::regular(11.5), color);
    let (rect, response) =
        ui.allocate_exact_size(galley.size() + vec2(12.0, 4.0), Sense::hover());
    ui.painter().rect_filled(rect, 4.0, theme::alpha(color, 0.18));
    ui.painter().galley(rect.min + vec2(6.0, 2.0), galley, color);
    response
}

fn training(ui: &mut Ui, view: &RaceView, horse: &Horse) {
    // Only what matters on this course; everything if the course is unknown.
    let distance = view.analysis.course.map(|_| physics::distance_category(view.analysis.distance));
    let surface = GameData::global().surface(view.analysis.course);
    section(ui, "Aptitudes", |ui| {
        ui.horizontal_wrapped(|ui| {
            let mut show = |name: &str, value: Option<i32>| {
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(muted(name));
                    ui.label(strong(labels::aptitude(value)).color(grade_color(value)));
                });
            };
            for (i, name) in ["Turf", "Dirt"].into_iter().enumerate() {
                if surface == 0 || surface as usize == i + 1 {
                    show(name, horse.ground_aptitude[i]);
                }
            }
            for (i, name) in ["Sprint", "Mile", "Medium", "Long"].into_iter().enumerate() {
                if distance.is_none_or(|d| d == i + 1) {
                    show(name, horse.distance_aptitude[i]);
                }
            }
            let style = horse.strategy();
            let value = usize::try_from(style - 1).ok().and_then(|i| horse.style_aptitude.get(i));
            show(labels::running_style(style), value.copied().flatten());
        });
        if horse.modified_in_lobby {
            ui.label(strong("Modified in Lobby Builder").color(theme::WARNING));
            ui.label("Stats or skills were edited.");
        }
        if let Some(fans) = horse.fan_count.filter(|fans| *fans > 0.0) {
            ui.label(muted(format!("Fans: {}", furlong_core::json::thousands(fans))));
        }
    });
    if horse.deck.is_empty() {
        return;
    }
    section(ui, "Support deck", |ui| {
        for card in &horse.deck {
            ui.horizontal(|ui| {
                chip(ui, &format!("LB {}", card.limit_break), theme::ACCENT);
                let name = Database::global().support_cards.get(&card.id).cloned();
                let name = name.unwrap_or_else(|| format!("Support card {}", card.id));
                ui.add(egui::Label::new(&name).truncate()).on_hover_text(name);
            });
        }
    });
}

fn grade_color(value: Option<i32>) -> Color32 {
    match value {
        Some(8..) => theme::GOLD,
        Some(7) => Color32::from_rgb(255, 146, 92),
        Some(6) => Color32::from_rgb(255, 128, 170),
        Some(5) => theme::GOOD,
        Some(4) => theme::ACCENT,
        _ => theme::MUTED,
    }
}

fn factor_category(id: i32) -> i32 {
    match (id.to_string().len(), id.to_string().as_bytes()[0]) {
        (3, _) => 1,
        (4, _) => 2,
        (8, _) => 3,
        (7, b'1' | b'3') => 4,
        _ => 5,
    }
}

fn factor_color(id: i32) -> Color32 {
    match factor_category(id) {
        1 => Color32::from_rgb(55, 183, 244),
        2 => Color32::from_rgb(255, 118, 178),
        3 => Color32::from_rgb(120, 208, 96),
        4 => Color32::from_rgb(200, 162, 200),
        _ => theme::TEXT,
    }
}

/// Factors of one side of the family, added up by name: `(id, name, stars)`.
fn total_factors(parents: &[&Parent]) -> Vec<(i32, String, i32)> {
    let mut totals: Vec<(i32, String, i32)> = Vec::new();
    for &(id, level) in parents.iter().flat_map(|p| &p.factors) {
        let known = Database::global().text(147, id);
        let name = known.map_or_else(|| format!("Factor {id}"), str::to_owned);
        let level = if level == 0 && known.is_some() && factor_category(id) <= 3 {
            id % 100
        } else {
            level
        };
        match totals.iter_mut().find(|(_, other, _)| *other == name) {
            Some(total) => total.2 += level,
            None => totals.push((id, name, level)),
        }
    }
    totals.sort_by_key(|(id, _, _)| (factor_category(*id), *id));
    totals
}

fn parents(ui: &mut Ui, horse: &Horse, icons: &mut Icons) {
    section(ui, "Parents", |ui| {
        for side in [1, 2] {
            let mut group: Vec<&Parent> =
                horse.parents.iter().filter(|p| p.position / 10 == side).collect();
            if group.is_empty() {
                continue;
            }
            group.sort_by_key(|p| p.position);
            ui.horizontal(|ui| {
                for (i, parent) in group.iter().enumerate() {
                    let size = if i == 0 { 44.0 } else { 32.0 };
                    let name = icons::portrait(parent.card_id, parent.card_id / 100);
                    let response = icons.show(ui, &name, size);
                    if let Some(card) = Database::global().cards.get(&parent.card_id) {
                        response.on_hover_text(card);
                    }
                }
            });
            let factors = total_factors(&group);
            if factors.is_empty() {
                ui.label(muted("No factors"));
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(5.0, 4.0);
                for (id, name, stars) in factors {
                    chip(ui, &format!("{name} {stars}★"), factor_color(id));
                }
            });
            ui.add_space(4.0);
        }
    });
}
