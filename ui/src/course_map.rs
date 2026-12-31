//! Outline of the course seen from above.

use egui::{pos2, Color32, Painter, Pos2, Rect, Shape, Stroke};
use furlong_core::gamedata::{CourseShape, GameData};

use crate::theme;

const STRAIGHT: Color32 = Color32::from_rgb(110, 160, 190);
const CORNER: Color32 = Color32::from_rgb(214, 150, 96);

/// Fits the course into `area`, mirrored the way the game shows it.
fn project(shape: &CourseShape, area: Rect) -> Vec<Pos2> {
    let bounds = |axis: usize| {
        let values = shape.points.iter().map(|p| p[axis]);
        values.fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)))
    };
    let ((x0, x1), (z0, z1)) = (bounds(0), bounds(1));
    let (width, depth) = ((x1 - x0).max(1.0), (z1 - z0).max(1.0));
    let scale = (f64::from(area.width()) / width).min(f64::from(area.height()) / depth);
    let center = area.center();
    shape
        .points
        .iter()
        .map(|[x, z]| {
            let dx = (x - (x0 + x1) / 2.0) * scale;
            let dz = (z - (z0 + z1) / 2.0) * scale;
            pos2(center.x - dx as f32, center.y + dz as f32)
        })
        .collect()
}

/// The part of the outline between two shares (0–1) of the course.
fn part(points: &[Pos2], from: f64, to: f64) -> Vec<Pos2> {
    let last = points.len() - 1;
    let at = |share: f64| {
        let scaled = share.clamp(0.0, 1.0) * last as f64;
        let i = (scaled as usize).min(last.saturating_sub(1));
        points[i].lerp(points[i + 1], (scaled - i as f64) as f32)
    };
    let (start, end) = (from.clamp(0.0, 1.0) * last as f64, to.clamp(0.0, 1.0) * last as f64);
    if end <= start {
        return Vec::new();
    }
    let inner = points.iter().enumerate().filter(|(i, _)| *i as f64 > start && (*i as f64) < end);
    let mut out = vec![at(from)];
    out.extend(inner.map(|(_, p)| *p));
    out.push(at(to));
    out
}

/// Draws the course and marks the stretch between `from` and `to` metres.
pub fn draw(painter: &Painter, area: Rect, course: Option<i32>, from: f64, to: f64) {
    let data = GameData::global();
    let Some(id) = course else { return };
    let (Some(shape), Some(course)) = (data.shapes.get(&id), data.courses.get(&id)) else {
        return;
    };
    if shape.points.len() < 2 || shape.distance <= 0.0 {
        return;
    }
    painter.rect_filled(area, 6.0, theme::alpha(theme::BACKGROUND, 0.85));
    let points = project(shape, area.shrink(12.0));
    let line = |from: f64, to: f64, stroke: Stroke| {
        let points = part(&points, from / shape.distance, to / shape.distance);
        if points.len() > 1 {
            painter.add(Shape::line(points, stroke));
        }
    };
    line(0.0, shape.distance, Stroke::new(3.0, theme::BORDER));
    for s in &course.straights {
        line(s.start, s.end, Stroke::new(3.0, STRAIGHT));
    }
    for c in &course.corners {
        line(c.start, c.start + c.length, Stroke::new(3.0, CORNER));
    }
    line(from, to, Stroke::new(5.0, theme::GOLD));
    if let Some(head) = part(&points, 0.0, to / shape.distance).last() {
        painter.circle(*head, 4.0, Color32::WHITE, Stroke::new(1.5, Color32::BLACK));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_follow_the_outline() {
        let points = [pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(10.0, 10.0)];
        assert_eq!(part(&points, 0.0, 1.0), points);
        assert_eq!(
            part(&points, 0.25, 0.75),
            [pos2(5.0, 0.0), pos2(10.0, 0.0), pos2(10.0, 5.0)]
        );
        assert!(part(&points, 0.5, 0.5).is_empty());
    }

    #[test]
    fn every_course_shape_projects_into_its_area() {
        let area = Rect::from_min_max(pos2(0.0, 0.0), pos2(200.0, 100.0));
        for shape in GameData::global().shapes.values().filter(|s| s.points.len() > 1) {
            assert!(project(shape, area).iter().all(|p| area.expand(0.1).contains(*p)));
        }
    }
}
