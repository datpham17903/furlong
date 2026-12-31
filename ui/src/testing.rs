//! Races for the unit tests.

use std::io::Read;
use std::sync::Arc;

use furlong_core::json::parse_race_file;

use crate::view::RaceView;

/// `(name, JSON)` of the generated races in the core crate.
pub fn golden_races() -> Vec<(String, String)> {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/golden");
    let mut paths: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|item| item.unwrap().path())
        .filter(|path| path.to_string_lossy().ends_with(".input.gz"))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|path| {
            let mut text = String::new();
            let file = std::fs::File::open(&path).unwrap();
            flate2::read::GzDecoder::new(file).read_to_string(&mut text).unwrap();
            (path.file_name().unwrap().to_string_lossy().into_owned(), text)
        })
        .collect()
}

pub fn views(text: &str) -> Vec<RaceView> {
    let races = parse_race_file(text, "test.json").unwrap();
    races.into_iter().map(|race| RaceView::new(Arc::new(race))).collect()
}
