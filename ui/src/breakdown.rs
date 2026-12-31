//! Where on the course each skill was active.

use egui::{pos2, vec2, Align2, Color32, CornerRadius, Id, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui};
use furlong_core::db::Database;
use furlong_core::gamedata::{Course, GameData, Slope};
use furlong_core::table::{Activation, Row};
use furlong_core::{js_round, labels};

use crate::icons::{self, Icons};
use crate::theme::{self, bold, muted, regular, strong};
use crate::view::RaceView;

const STRAIGHT: Color32 = Color32::from_rgb(0xA3, 0xE6, 0x35);
const CORNER: Color32 = Color32::from_rgb(0x10, 0xB9, 0x81);
const SKILL: Color32 = Color32::from_rgb(0x65, 0xD2, 0x83);
const UPHILL: Color32 = Color32::from_rgb(0xFB, 0xBF, 0x24);
const DOWNHILL: Color32 = Color32::from_rgb(0x60, 0xA5, 0xFA);

const RANKS: [u32; 18] = [
    0xfbbf24, 0xcbd5e1, 0xb45309, 0x3b82f6, 0x10b981, 0xa855f7, 0xec4899, 0xef4444, 0xf97316,
    0x84cc16, 0x14b8a6, 0x0ea5e9, 0x6366f1, 0xd946ef, 0xf43f5e, 0x8b5cf6, 0x059669, 0xdc2626,
];

fn rank_color(rank: usize) -> Color32 {
    let [_, r, g, b] = RANKS[rank.saturating_sub(1) % RANKS.len()].to_be_bytes();
    Color32::from_rgb(r, g, b)
}

/// Black or white, whichever is easier to read on `background`.
pub fn ink(background: Color32) -> Color32 {
    let [r, g, b, _] = background.to_array().map(f32::from);
    if 0.299 * r + 0.587 * g + 0.114 * b > 140.0 { Color32::BLACK } else { Color32::WHITE }
}

/// One line of the list: a single activation, or all that fired at the start.
struct Entry<'a> {
    name: String,
    activations: Vec<&'a Activation>,
}

fn entries(row: &Row) -> Vec<Entry<'_>> {
    let mut sorted: Vec<&Activation> = row.activations.iter().collect();
    sorted.sort_by(|a, b| a.time.unwrap_or(0.0).total_cmp(&b.time.unwrap_or(0.0)));
    let at_start = |a: &&Activation| a.start() == 0.0 && a.duration == 0.0;
    let single = |a| Entry { name: Activation::clone(a).name, activations: vec![a] };
    let (start, rest): (Vec<_>, Vec<_>) = sorted.iter().copied().partition(at_start);
    if start.len() < 2 {
        return sorted.into_iter().map(single).collect();
    }
    let group = Entry { name: format!("{} Start Skills", start.len()), activations: start };
    std::iter::once(group).chain(rest.into_iter().map(single)).collect()
}

fn is_gold(activation: &Activation) -> bool {
    let skill = activation.skill.and_then(|id| Database::global().skills.get(&id));
    skill.is_some_and(|s| matches!(s.rarity, 2 | 3))
}

fn bar_color(activation: &Activation) -> Color32 {
    if is_gold(activation) { theme::GOLD } else { SKILL }
}

pub fn show(ui: &mut Ui, view: &RaceView, row: &Row, icons: &mut Icons) {
    let distance = view.analysis.distance.max(1.0);
    let entries = entries(row);
    // The course is drawn first, so it uses the hover state of the last frame.
    let hover_id = Id::new(("breakdown-hover", row.index));
    let hovered: Option<usize> = ui.data(|d| d.get_temp(hover_id)).flatten();
    let highlight: Vec<(f64, f64)> = hovered
        .and_then(|i| entries.get(i))
        .map(|e| e.activations.iter().flat_map(|a| a.segments.iter().copied()).collect())
        .unwrap_or_default();

    theme::panel().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;
        let top = ui.cursor().top();
        let width = ui.available_width();
        let left = ui.cursor().left();
        let x = |d: f64| left + (d / distance).clamp(0.0, 1.0) as f32 * width;
        if let Some(course) = GameData::global().course(view.analysis.course) {
            ui.label(theme::small("Course layout"));
            elevation(ui, course, distance, &x);
            segments(ui, course, distance, &x);
        }
        if !row.positions.is_empty() {
            ui.label(theme::small("Race position"));
            positions(ui, row, &x);
        }
        let bottom = ui.min_rect().bottom();
        for (start, end) in highlight {
            let area = Rect::from_min_max(pos2(x(start), top), pos2(x(end).max(x(start) + 2.0), bottom));
            let fill = Color32::from_white_alpha(38);
            ui.painter().rect(area, 2.0, fill, Stroke::new(1.0, Color32::WHITE), StrokeKind::Inside);
        }
    });

    if entries.is_empty() {
        ui.label(muted("No skill activations recorded."));
    }
    let mut now_hovered = None;
    ui.spacing_mut().item_spacing.y = 2.0;
    for (i, entry) in entries.iter().enumerate() {
        if line(ui, entry, distance, icons) {
            now_hovered = Some(i);
        }
    }
    ui.data_mut(|d| d.insert_temp(hover_id, now_hovered));
}

/// Height profile in the colors of the race phases, with distance marks.
fn elevation(ui: &mut Ui, course: &Course, distance: f64, x: &dyn Fn(f64) -> f32) {
    let mut points: Vec<f64> = vec![0.0, distance];
    for slope in &course.slopes {
        points.extend([slope.start, slope.end()].map(|d| d.clamp(0.0, distance)));
    }
    points.sort_by(f64::total_cmp);
    points.dedup();
    let slope_at = |d: f64| course.slopes.iter().find(|s| s.contains(d));
    let mut heights = vec![(0.0, 0.0)];
    let mut height = 0.0;
    for pair in points.windows(2) {
        let grade = slope_at((pair[0] + pair[1]) / 2.0).map_or(0.0, |s| s.slope / 10000.0);
        height += (pair[1] - pair[0]) * grade;
        heights.push((pair[1], height));
    }
    let (low, high) =
        heights.iter().fold((0.0f64, 0.0f64), |(lo, hi), (_, h)| (lo.min(*h), hi.max(*h)));

    let phases = [0.0, distance / 6.0, distance * 2.0 / 3.0, distance * 5.0 / 6.0, distance];
    let mut marks: Vec<(f64, String, Color32)> = phases[1..4]
        .iter()
        .map(|&d| (d, format!("{}m", js_round(d)), theme::TEXT))
        .collect();
    for &d in points.iter().filter(|d| **d > 0.0 && **d < distance) {
        let touches = |s: &&Slope| (s.start == d || s.end() == d) && s.slope != 0.0;
        if let Some(slope) = course.slopes.iter().find(touches) {
            let (arrow, color) = if slope.slope > 0.0 { ("⬆", UPHILL) } else { ("⬇", DOWNHILL) };
            marks.push((d, format!("{arrow}{}m", js_round(d)), color));
        }
    }
    let rows = marks_layout(ui, &marks, x);
    let label_rows = rows.iter().max().map_or(0, |r| r + 1) as f32;
    let label_height = label_rows * 15.0 + 2.0;
    let size = vec2(ui.available_width(), label_height + 44.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let ground = rect.bottom();
    let y = |h: f64| {
        let share = (high - h) / (high - low).max(1.0);
        rect.top() + label_height + 5.0 + share as f32 * 30.0
    };
    let height_at = |d: f64| {
        let next = heights.partition_point(|(at, _)| *at < d).clamp(1, heights.len() - 1);
        let ((a, ha), (b, hb)) = (heights[next - 1], heights[next]);
        if b > a { ha + (hb - ha) * ((d - a) / (b - a)).clamp(0.0, 1.0) } else { hb }
    };
    for (phase, color) in phases.windows(2).zip(theme::PHASES) {
        let inside = points.iter().copied().filter(|d| *d > phase[0] && *d < phase[1]);
        let stops: Vec<f64> =
            std::iter::once(phase[0]).chain(inside).chain(std::iter::once(phase[1])).collect();
        // One convex piece per stretch: the whole profile need not be convex.
        for pair in stops.windows(2) {
            let corners = vec![
                pos2(x(pair[0]), ground),
                pos2(x(pair[0]), y(height_at(pair[0]))),
                pos2(x(pair[1]), y(height_at(pair[1]))),
                pos2(x(pair[1]), ground),
            ];
            ui.painter().add(flat_polygon(corners, theme::alpha(color, 0.85)));
        }
    }
    for ((d, text, color), row) in marks.iter().zip(rows) {
        let top = rect.top() + row as f32 * 15.0;
        let line = Stroke::new(1.0, theme::alpha(*color, 0.55));
        ui.painter().vline(x(*d), top + 13.0..=ground, line);
        let galley = ui.painter().layout_no_wrap(text.clone(), regular(11.0), *color);
        let limit = (rect.right() - galley.size().x).max(rect.left());
        let left = (x(*d) - galley.size().x / 2.0).clamp(rect.left(), limit);
        ui.painter().galley(pos2(left, top), galley, *color);
    }
}

/// A polygon without anti-aliased edges, so neighbours show no seam.
pub fn flat_polygon(points: Vec<Pos2>, color: Color32) -> Shape {
    let mut mesh = egui::Mesh::default();
    for point in &points {
        mesh.colored_vertex(*point, color);
    }
    for i in 2..points.len() as u32 {
        mesh.add_triangle(0, i - 1, i);
    }
    Shape::mesh(mesh)
}

/// Row for each mark so that the labels do not overlap.
fn marks_layout(ui: &Ui, marks: &[(f64, String, Color32)], x: &dyn Fn(f64) -> f32) -> Vec<usize> {
    let mut order: Vec<usize> = (0..marks.len()).collect();
    order.sort_by(|&a, &b| marks[a].0.total_cmp(&marks[b].0));
    let mut ends: Vec<f32> = Vec::new();
    let mut rows = vec![0; marks.len()];
    for i in order {
        let (d, text, color) = &marks[i];
        let half = ui.painter().layout_no_wrap(text.clone(), regular(11.0), *color).size().x / 2.0;
        let (left, right) = (x(*d) - half, x(*d) + half + 6.0);
        let row = ends.iter().position(|end| left >= *end).unwrap_or(ends.len());
        if row == ends.len() {
            ends.push(right);
        } else {
            ends[row] = right;
        }
        rows[i] = row;
    }
    rows
}

/// Straights and corners.
fn segments(ui: &mut Ui, course: &Course, distance: f64, x: &dyn Fn(f64) -> f32) {
    let mut parts: Vec<(f64, f64, Color32, String, String)> = Vec::new();
    for (i, corner) in course.corners.iter().enumerate() {
        let number = labels::corner_number(i, course.corners.len());
        let end = corner.start + corner.length;
        parts.push((corner.start, end, CORNER, format!("C{number}"), format!("Corner {number}")));
    }
    for (i, straight) in course.straights.iter().enumerate() {
        let (short, long) = (format!("S{}", i + 1), format!("Straight {}", i + 1));
        parts.push((straight.start, straight.end, STRAIGHT, short, long));
    }
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    for (start, end, color, short, long) in parts {
        let end = end.min(distance);
        if end <= start {
            continue;
        }
        let area = Rect::from_x_y_ranges(x(start)..=x(end) - 1.0, rect.y_range());
        ui.painter().rect_filled(area, 0.0, color);
        if area.width() > 18.0 {
            theme::text(
                ui.painter(),
                area.center(),
                Align2::CENTER_CENTER,
                short,
                bold(11.0),
                Color32::BLACK,
            );
        }
        ui.interact(area, ui.id().with((&long, start as i64)), Sense::hover())
            .on_hover_text(format!("{long} ({}m - {}m)", js_round(start), js_round(end)));
    }
}

fn positions(ui: &mut Ui, row: &Row, x: &dyn Fn(f64) -> f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    for (i, part) in row.positions.iter().enumerate() {
        let (from, to) = (x(part.start), x(part.end));
        if to <= from {
            continue;
        }
        let color = rank_color(part.rank);
        let area = Rect::from_x_y_ranges(from..=to, rect.y_range());
        ui.painter().rect_filled(area, 0.0, color);
        ui.painter().vline(to, rect.y_range(), Stroke::new(1.0, Color32::from_black_alpha(60)));
        if area.width() > 14.0 {
            let (at, font) = (area.center(), bold(11.0));
            theme::text(ui.painter(), at, Align2::CENTER_CENTER, part.rank, font, ink(color));
        }
        let range = format!("{}m - {}m", js_round(part.start), js_round(part.end));
        ui.interact(area, ui.id().with(("position", i)), Sense::hover())
            .on_hover_text(format!("Position {} ({range})", part.rank));
    }
}

/// Draws one entry and returns whether the pointer is on it.
fn line(ui: &mut Ui, entry: &Entry, distance: f64, icons: &mut Icons) -> bool {
    let first = entry.activations[0];
    let percent = |d: f64| js_round((d / distance).clamp(0.0, 1.0) * 100.0);
    let range = if entry.activations.len() > 1 {
        "Activation: 0m (0%)".to_owned()
    } else if first.is_mode() {
        format!("Total duration: {:.1}s", first.duration)
    } else if first.instant {
        format!("Activation: {}m ({}%)", js_round(first.start()), percent(first.start()))
    } else {
        format!(
            "Activation: {}m-{}m ({}%-{}%), {:.1}s",
            js_round(first.start()),
            js_round(first.end()),
            percent(first.start()),
            percent(first.end()),
            first.duration
        )
    };
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let hovered = response.contains_pointer();
    let fill = if hovered { theme::HOVER } else { theme::PANEL };
    ui.painter().rect_filled(rect, CornerRadius::same(4), fill);

    let split = rect.left() + rect.width() * 0.42;
    let mut left = rect.left() + 8.0;
    for (i, activation) in entry.activations.iter().take(6).enumerate() {
        let icon = Rect::from_min_size(pos2(left, rect.center().y - 12.0), vec2(24.0, 24.0));
        icons.paint(ui.painter(), &icons::skill(activation.icon), icon, Color32::WHITE);
        if entry.activations.len() > 1 {
            let id = ui.id().with((&entry.name, i));
            ui.interact(icon, id, Sense::hover()).on_hover_text(&activation.name);
        }
        left += 27.0;
    }
    let at = pos2(left + 3.0, rect.center().y);
    let width = split - left - 8.0;
    let name = theme::clipped_text(
        ui.painter(),
        at,
        Align2::LEFT_CENTER,
        &entry.name,
        regular(13.0),
        theme::TEXT,
        width,
    );
    let help = match (entry.activations.len(), entry.name.as_str()) {
        (2.., _) => {
            let names = entry.activations.iter().map(|a| a.name.as_str());
            names.collect::<Vec<_>>().join("\n")
        }
        (_, "Pace Up Mode") => "For front runners, both speed up mode and overtake mode are \
                                treated as pace up mode here"
            .to_owned(),
        _ => entry.name.clone(),
    };
    ui.interact(name, ui.id().with((&entry.name, "name")), Sense::hover()).on_hover_text(help);

    let at = pos2(split, rect.top() + 12.0);
    let width = rect.right() - split - 8.0;
    let color = theme::MUTED;
    theme::clipped_text(ui.painter(), at, Align2::LEFT_CENTER, &range, regular(11.5), color, width);
    let track = Rect::from_min_size(pos2(split, rect.bottom() - 14.0), vec2(width, 7.0));
    ui.painter().rect_filled(track, 2.0, theme::BACKGROUND);
    for activation in &entry.activations {
        for &(start, end) in &activation.segments {
            let share = |d: f64| (d / distance).clamp(0.0, 1.0) as f32 * track.width();
            let (from, to) = (share(start), share(end).max(share(start) + 2.0));
            let area = Rect::from_x_y_ranges(
                track.left() + from..=track.left() + to,
                track.y_range(),
            );
            ui.painter().rect_filled(area.intersect(track), 1.0, bar_color(activation));
        }
    }
    hovered
}

pub fn title(view: &RaceView, row: &Row) -> egui::RichText {
    strong(format!("Skill activations: {}", view.names[row.index])).size(15.0)
}
