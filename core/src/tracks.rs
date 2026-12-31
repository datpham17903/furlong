//! Course selection and lane geometry.

use crate::gamedata::{Course, GameData};
use crate::labels;
use crate::sim::RaceSim;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CourseSource {
    /// Named by the race file.
    Detected,
    /// Taken from the closest Champions Meeting on the same distance.
    Guessed,
    /// First course with the right distance.
    Fallback,
    Unknown,
}

pub fn course_name(course: &Course) -> String {
    let track = GameData::global().track_names.get(&course.race_track_id);
    let suffix = match course.course {
        2 => " (inner)",
        3 => " (outer)",
        _ => "",
    };
    format!(
        "{} {} {}m{suffix}",
        track.map_or("Unknown", String::as_str),
        labels::surface(course.surface),
        course.distance
    )
}

/// Courses with this distance, as `(id, name)`.
pub fn available_courses(distance: f64) -> Vec<(i32, String)> {
    let courses = GameData::global().courses.iter();
    courses
        .filter(|(_, c)| distance > 0.0 && c.distance == distance)
        .map(|(&id, c)| (id, course_name(c)))
        .collect()
}

/// Days since 1970-01-01 for a `YYYY-MM-DD` date.
fn days(date: &str) -> Option<i64> {
    let mut parts = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let day_of_year = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let year_of_era = y.rem_euclid(400);
    Some(era * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year
        - 719_468)
}

/// Picks the course for a race; `now` is in seconds since the epoch.
pub fn resolve_course(
    detected: Option<i32>,
    distance: f64,
    now: u64,
) -> (Option<i32>, CourseSource) {
    let data = GameData::global();
    let same_distance: Vec<_> =
        data.courses.iter().filter(|(_, c)| distance > 0.0 && c.distance == distance).collect();
    let Some(&(&first, _)) = same_distance.first() else {
        return (None, CourseSource::Unknown);
    };
    if let Some(id) = detected.filter(|id| data.courses.contains_key(id)) {
        return (Some(id), CourseSource::Detected);
    }
    let today = now as f64 / 86400.0;
    let mut cups: Vec<_> = data
        .cups
        .iter()
        .filter(|c| c.distance == distance)
        .filter_map(|c| Some((days(&c.date)? as f64, c)))
        .collect();
    cups.sort_by(|a, b| a.0.total_cmp(&b.0));
    let past = cups.iter().rev().find(|c| c.0 <= today);
    let cup = past
        .filter(|c| today - c.0 < 14.0)
        .or_else(|| cups.iter().find(|c| c.0 > today))
        .or(past);
    let guess = cup.and_then(|(_, cup)| {
        let track = data.track_names.iter().find(|(_, name)| **name == cup.track)?.0;
        same_distance
            .iter()
            .find(|(_, c)| c.race_track_id == *track && c.surface == cup.surface)
            .map(|(id, _)| **id)
    });
    match guess {
        Some(id) => (Some(id), CourseSource::Guessed),
        None => (Some(first), CourseSource::Fallback),
    }
}

/// Distance each runner lost to running wide, per frame: `[frame][runner]`.
///
/// Speed is measured along the runner's own path while distance is measured on
/// the inner rail, so the difference is what the wider path cost.
pub fn lane_loss(sim: &RaceSim, course: Option<i32>) -> Option<Vec<Vec<f64>>> {
    let data = GameData::global();
    let course = course?;
    if data.shapes.get(&course)?.points.len() < 2 || !data.base_ratios.contains_key(&course) {
        return None;
    }
    let runners = sim.frames.first()?.horses.len();
    let mut loss = vec![vec![0.0; runners]];
    for pair in sim.frames.windows(2) {
        let dt = pair[1].time - pair[0].time;
        let previous = loss.last().expect("starts with one row");
        let row = (0..runners)
            .map(|i| {
                if dt <= 0.0 {
                    return previous[i];
                }
                let (a, b) = (&pair[0].horses[i], &pair[1].horses[i]);
                let along_path = f64::from(a.speed.min(b.speed)) / 100.0 * dt;
                let along_rail = (b.distance - a.distance).max(0.0);
                previous[i] + (along_path - along_rail).max(0.0)
            })
            .collect();
        loss.push(row);
    }
    Some(loss)
}

/// Lane loss of each runner at its own finish.
pub fn lane_loss_at_finish(sim: &RaceSim, loss: &[Vec<f64>]) -> Vec<f64> {
    sim.results
        .iter()
        .enumerate()
        .map(|(i, result)| {
            let time = result.finish_time_raw;
            let next = sim.frames.partition_point(|f| f.time < time);
            match (next, sim.frames.get(next)) {
                (0, _) => loss[0][i],
                (_, None) => loss.last().map_or(0.0, |row| row[i]),
                (_, Some(frame)) => {
                    let start = sim.frames[next - 1].time;
                    let ratio = (time - start) / (frame.time - start);
                    loss[next - 1][i] + (loss[next][i] - loss[next - 1][i]) * ratio
                }
            }
        })
        .collect()
}
