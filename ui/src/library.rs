//! Finds saved races and analyses them in the background.

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use furlong_core::json::{parse_race, parse_race_file};
use furlong_core::race::Race;
use serde_json::Value;

use crate::view::RaceView;

const SCAN_INTERVAL: Duration = Duration::from_secs(2);
/// A file that is still being written fails to parse, so new files get a few
/// more attempts.
const ATTEMPTS: usize = 12;
const RETRY_DELAY: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    /// Folder below the race folder: "Room match", "Team trials", …
    pub category: String,
    pub name: String,
    pub modified: SystemTime,
    pub size: u64,
}

pub enum Event {
    /// The complete list, newest first.
    Entries(Vec<Entry>),
    /// The race folder could not be read.
    NoFolder(PathBuf),
    /// Saved while the game was running.
    New(Entry),
    Loaded { path: PathBuf, live: bool, races: Result<Vec<RaceView>, String> },
    Analysed { path: PathBuf, index: usize, view: Box<RaceView> },
    Failed { path: PathBuf, message: String },
    /// The race with this number, which the game is about to show.
    Live { number: u64, view: Result<Box<RaceView>, String> },
}

enum Job {
    Load { path: PathBuf, live: bool },
    Analyse { path: PathBuf, index: usize, race: Arc<Race>, course: i32 },
    Live { number: u64, race: Arc<Value> },
}

pub struct Library {
    folders: Sender<PathBuf>,
    jobs: Sender<Job>,
    events: Receiver<Event>,
}

impl Library {
    pub fn new(folder: PathBuf) -> Self {
        let (events_in, events) = channel();
        let (jobs, jobs_out) = channel();
        let (folders, folders_out) = channel();
        let scanner_events = events_in.clone();
        spawn("furlong-scan", move || scan_loop(folder, folders_out, scanner_events));
        spawn("furlong-load", move || work_loop(jobs_out, events_in));
        Self { folders, jobs, events }
    }

    pub fn set_folder(&self, folder: PathBuf) {
        let _ = self.folders.send(folder);
    }

    pub fn load(&self, path: PathBuf, live: bool) {
        let _ = self.jobs.send(Job::Load { path, live });
    }

    pub fn analyse(&self, path: PathBuf, index: usize, race: Arc<Race>, course: i32) {
        let _ = self.jobs.send(Job::Analyse { path, index, race, course });
    }

    /// Analyses a race that was read from the game, for the overlay.
    pub fn analyse_live(&self, number: u64, race: Arc<Value>) {
        let _ = self.jobs.send(Job::Live { number, race });
    }

    pub fn poll(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

fn spawn(name: &str, body: impl FnOnce() + Send + 'static) {
    // Both threads end once the `Library` is dropped.
    let _ = std::thread::Builder::new().name(name.into()).spawn(body);
}

/// All `*.json` files in `folder` and its direct subfolders, newest first.
pub fn scan(folder: &Path) -> std::io::Result<Vec<Entry>> {
    fn add(folder: &Path, category: &str, out: &mut Vec<Entry>) -> std::io::Result<Vec<PathBuf>> {
        let mut folders = Vec::new();
        for item in std::fs::read_dir(folder)?.flatten() {
            let path = item.path();
            let Ok(meta) = item.metadata() else { continue };
            if meta.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")) {
                out.push(Entry {
                    name: path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
                    category: category.to_owned(),
                    modified: meta.modified().unwrap_or(UNIX_EPOCH),
                    size: meta.len(),
                    path,
                });
            }
        }
        Ok(folders)
    }
    let mut out = Vec::new();
    for sub in add(folder, "", &mut out)? {
        let category = sub.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let _ = add(&sub, &category, &mut out);
    }
    out.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| b.name.cmp(&a.name)));
    Ok(out)
}

fn scan_loop(mut folder: PathBuf, folders: Receiver<PathBuf>, events: Sender<Event>) {
    // `None` until the folder has been read once, so that races from earlier
    // sessions do not count as new.
    let mut known: Option<HashMap<PathBuf, (SystemTime, u64)>> = None;
    let mut missing = false;
    loop {
        match scan(&folder) {
            Ok(entries) => {
                let current: HashMap<_, _> =
                    entries.iter().map(|e| (e.path.clone(), (e.modified, e.size))).collect();
                if known.as_ref() != Some(&current) {
                    if let Some(known) = &known {
                        let changed = |e: &&Entry| {
                            known.get(&e.path).map(|k| k.0) != Some(e.modified) && e.size > 0
                        };
                        // Oldest first, so the latest race ends up on screen.
                        for entry in entries.iter().rev().filter(changed) {
                            if events.send(Event::New(entry.clone())).is_err() {
                                return;
                            }
                        }
                    }
                    if events.send(Event::Entries(entries)).is_err() {
                        return;
                    }
                }
                known = Some(current);
                missing = false;
            }
            Err(_) => {
                if !missing && events.send(Event::NoFolder(folder.clone())).is_err() {
                    return;
                }
                missing = true;
                // The folder is created with the first race that is saved, so
                // everything that shows up later is new.
                known = Some(HashMap::new());
            }
        }
        match folders.recv_timeout(SCAN_INTERVAL) {
            Ok(next) => {
                (folder, known, missing) = (next, None, false);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn work_loop(jobs: Receiver<Job>, events: Sender<Event>) {
    while let Ok(job) = jobs.recv() {
        let event = match job {
            Job::Load { path, live } => {
                let races = load(&path, if live { ATTEMPTS } else { 1 });
                Event::Loaded { path, live, races }
            }
            Job::Analyse { path, index, race, course } => {
                match guarded(|| Ok(RaceView::with_course(race, course))) {
                    Ok(view) => Event::Analysed { path, index, view: Box::new(view) },
                    Err(message) => Event::Failed { path, message },
                }
            }
            Job::Live { number, race } => {
                let view = guarded(|| {
                    let race = parse_race(race.as_ref().clone(), "")?.into_iter().next();
                    let race = race.ok_or("The race is empty.")?;
                    Ok(Box::new(RaceView::new(Arc::new(race))))
                });
                Event::Live { number, view }
            }
        };
        if events.send(event).is_err() {
            return;
        }
    }
}

/// A panic here must not take the game down.
fn guarded<T>(work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(work))
        .unwrap_or_else(|_| Err("This race could not be analysed (internal error).".into()))
}

pub fn load(path: &Path, attempts: usize) -> Result<Vec<RaceView>, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut last = String::new();
    for attempt in 0..attempts.max(1) {
        if attempt > 0 {
            std::thread::sleep(RETRY_DELAY);
        }
        let result = std::fs::read(path)
            .map_err(|e| format!("Could not read {name}: {e}"))
            .and_then(|bytes| {
                let text = String::from_utf8_lossy(&bytes);
                guarded(|| {
                    let races = parse_race_file(&text, &name).map_err(|e| e.to_string())?;
                    Ok(races.into_iter().map(|race| RaceView::new(Arc::new(race))).collect())
                })
            });
        match result {
            Ok(races) => return Ok(races),
            Err(message) => last = message,
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn wait_for(library: &Library, mut wanted: impl FnMut(&Event) -> bool) -> Event {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            match library.poll() {
                Some(event) if wanted(&event) => return event,
                Some(_) => {}
                None => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        panic!("timed out");
    }

    #[test]
    fn new_races_are_noticed_and_half_written_ones_retried() {
        let folder =
            std::env::temp_dir().join(format!("furlong-library-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("Room match")).unwrap();
        std::fs::write(folder.join("Room match/old.json"), "{}").unwrap();
        std::fs::write(folder.join("Room match/notes.txt"), "x").unwrap();

        let library = Library::new(folder.clone());
        let event = wait_for(&library, |e| matches!(e, Event::Entries(_) | Event::New(_)));
        let Event::Entries(entries) = event else { panic!("old files are not new") };
        assert_eq!(entries.len(), 1);
        assert_eq!((entries[0].category.as_str(), entries[0].name.as_str()), ("Room match", "old"));

        let race = crate::testing::golden_races().remove(0).1;
        let path = folder.join("Room match/new.json");
        std::fs::write(&path, &race[..race.len() / 2]).unwrap();
        let Event::New(entry) = wait_for(&library, |e| matches!(e, Event::New(_))) else {
            unreachable!()
        };
        library.load(entry.path, true);
        std::thread::sleep(Duration::from_millis(500));
        std::fs::write(&path, &race).unwrap();
        let loaded = wait_for(&library, |e| matches!(e, Event::Loaded { .. }));
        let Event::Loaded { races, live, .. } = loaded else { unreachable!() };
        assert!(live && !races.unwrap().is_empty());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
