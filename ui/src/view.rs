//! A race together with everything the interface shows about it.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use furlong_core::race::Race;
use furlong_core::table::{analyse, analyse_auto, Analysis};
use furlong_core::tracks::{available_courses, CourseSource};

use crate::graph::Timeline;
use crate::moment::Labels;

pub struct RaceView {
    pub race: Arc<Race>,
    pub analysis: Analysis,
    /// `None` once the user has picked the course.
    pub source: Option<CourseSource>,
    pub courses: Vec<(i32, String)>,
    pub labels: Labels,
    /// Per runner.
    pub timelines: Vec<Timeline>,
    pub names: Vec<String>,
}

impl RaceView {
    /// Works out the course by itself.
    pub fn new(race: Arc<Race>) -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let (analysis, source) = analyse_auto(&race, now);
        Self::build(race, analysis, Some(source))
    }

    pub fn with_course(race: Arc<Race>, course: i32) -> Self {
        let analysis = analyse(&race, Some(course));
        Self::build(race, analysis, None)
    }

    fn build(race: Arc<Race>, analysis: Analysis, source: Option<CourseSource>) -> Self {
        let runners = race.sim.results.len();
        let names: Vec<String> = (0..runners).map(|i| race.ranked_name(i)).collect();
        Self {
            courses: available_courses(analysis.distance),
            labels: Labels::new(&race, &analysis),
            timelines: (0..runners).map(|i| Timeline::new(&race, &names, i)).collect(),
            names,
            analysis,
            source,
            race,
        }
    }

    /// The runner to look at first: the player's in career races, where the
    /// others are mobs, and otherwise the winner.
    pub fn focus(&self) -> usize {
        let own = self.race.player.filter(|_| self.race.is_career());
        own.or_else(|| self.analysis.by_finish().first().map(|row| row.index)).unwrap_or(0)
    }
}
