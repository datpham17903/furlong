//! Compares this port with results of hakuraku's own TypeScript.
//!
//! The files in `tests/golden` come from `tools/golden/generate.mts`. Set
//! `FURLONG_GOLDEN` to check another directory of generated races.

use std::io::Read;
use std::path::{Path, PathBuf};

use furlong_core::analysis::{HpOutcome, Span};
use furlong_core::json::parse_race_file;
use furlong_core::lottery::Outcome;
use furlong_core::race::Race;
use furlong_core::table::{analyse_auto, Analysis};
use furlong_core::tracks::{available_courses, CourseSource};
use serde_json::{json, Value};

/// 2026-06-15, the date the generator pretends it is.
const NOW: u64 = 1_781_481_600;

fn load(path: &Path) -> String {
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap())
        .read_to_string(&mut text)
        .unwrap();
    text
}

struct Diff {
    race: String,
    found: Vec<String>,
}

impl Diff {
    fn check(&mut self, path: &str, ours: &Value, theirs: &Value) {
        match (ours, theirs) {
            (Value::Number(a), Value::Number(b)) => {
                let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
                if (a - b).abs() > 1e-7 * b.abs().max(1.0) {
                    self.report(path, ours, theirs);
                }
            }
            (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
                for (i, (a, b)) in a.iter().zip(b).enumerate() {
                    self.check(&format!("{path}[{i}]"), a, b);
                }
            }
            (Value::Object(a), Value::Object(b)) => {
                for (key, b) in b {
                    self.check(&format!("{path}.{key}"), a.get(key).unwrap_or(&Value::Null), b);
                }
            }
            _ if ours != theirs => self.report(path, ours, theirs),
            _ => {}
        }
    }

    fn report(&mut self, path: &str, ours: &Value, theirs: &Value) {
        let short = |v: &Value| v.to_string().chars().take(400).collect::<String>();
        let race = &self.race;
        self.found.push(format!("{race}{path}\n    ours   {}\n    theirs {}", short(ours), short(theirs)));
    }
}

fn spans(all: &[Vec<Span>]) -> Value {
    all.iter()
        .map(|list| list.iter().map(|s| json!([s.name, s.time, s.duration])).collect::<Value>())
        .collect()
}

fn sim(race: &Race) -> Value {
    let sim = &race.sim;
    let sums: Value = sim
        .frames
        .iter()
        .map(|f| {
            let mut sums = [0.0; 6];
            for (i, h) in f.horses.iter().enumerate() {
                let ints = [h.lane, h.speed, h.hp, h.temptation, h.block_front].map(f64::from);
                sums[0] += h.distance * (i + 1) as f64;
                for (sum, value) in sums[1..].iter_mut().zip(ints) {
                    *sum += value * (i + 1) as f64;
                }
            }
            json!([f.time, sums[0], sums[1], sums[2], sums[3], sums[4], sums[5]])
        })
        .collect();
    let event_sum: f64 = sim
        .events
        .iter()
        .map(|e| {
            e.time * f64::from(e.kind) + e.params.iter().map(|&p| f64::from(p)).sum::<f64>()
        })
        .sum();
    json!({
        "version": sim.version, "frames": sim.frames.len(), "events": sim.events.len(),
        "sums": sums, "eventSum": event_sum,
        "results": sim.results.iter().map(|r| json!([
            r.finish_order, r.finish_time_raw, r.start_delay, r.last_spurt_start, r.running_style,
        ])).collect::<Value>(),
    })
}

fn rows(race: &Race, analysis: &Analysis) -> Value {
    analysis
        .rows
        .iter()
        .map(|row| {
            let horse = race.horse(row.index).unwrap();
            let s = horse.stats;
            let mut counts: Vec<_> = row.activation_counts.iter().collect();
            counts.sort();
            json!({
                "index": row.index, "finish": row.finish_order, "name": horse.name,
                "subLabel": horse.sub_label(), "mood": horse.mood, "rankScore": horse.rank_score,
                "stats": [s.speed, s.stamina, s.power, s.guts, s.wisdom],
                "skills": horse.skills.iter().map(|s| json!([s.id, s.level])).collect::<Value>(),
                "style": race.sim.results[row.index].running_style,
                "deck": horse.deck.iter().map(|c| json!([c.position, c.id, c.limit_break]))
                    .collect::<Value>(),
                "parents": horse.parents.iter().map(|p| json!([p.position, p.card_id, p.factors]))
                    .collect::<Value>(),
                "points": row.skill_points, "lateStart": row.late_start,
                "target": row.spurt_target, "truncated": row.spurt_target_truncated,
                "observed": row.observed.speed, "observedTime": row.observed.time,
                "hpOutcome": row.hp_outcome.map(|o| match o {
                    HpOutcome::Died { distance, deficit, start_hp } => json!({
                        "type": "died", "distance": distance, "deficit": deficit, "startHp": start_hp,
                    }),
                    HpOutcome::Survived { hp, start_hp } => json!({
                        "type": "survived", "hp": hp, "startHp": start_hp,
                    }),
                }),
                "hpLate": row.hp_at_late_start, "required": row.required_hp,
                "hits": row.hp_hits.iter().map(|h| json!([
                    h.skill, h.caster, h.time, h.ratio, h.hp, h.self_cost, h.late_race,
                ])).collect::<Value>(),
                "rushedDuration": row.rushed_duration,
                "rushed": row.rushed.iter().map(|s| json!([s.name, s.time, s.duration]))
                    .collect::<Value>(),
                "restraint": row.restraint_worked,
                "impacts": sorted(row.spurt_impacts.iter().map(|(id, l)| json!([id, l])).collect()),
                "dueling": row.dueling_time, "downhill": row.downhill_time,
                "downhillEarly": row.downhill_before_late, "downhillLate": row.downhill_late,
                "paceUp": row.pace_up_time, "paceDown": row.pace_down_time,
                "gap": row.gap_to_previous, "counts": counts,
                "events": sorted(row.activations.iter().map(|a| json!([
                    a.skill.unwrap_or(-1), a.name, a.time, a.duration, a.start(), a.end(), a.instant,
                    a.icon, a.segments,
                ])).collect()),
                "positions": row.positions.iter().map(|p| json!([p.start, p.end, p.rank]))
                    .collect::<Value>(),
            })
        })
        .collect()
}

fn sorted(mut list: Vec<Value>) -> Value {
    list.sort_by_cached_key(|v| {
        let parts = v.as_array().unwrap();
        (parts[0].to_string(), parts[1].to_string(), parts.get(2).map(Value::to_string))
    });
    Value::Array(list)
}

fn ours(race: &Race, analysis: &Analysis, source: CourseSource) -> Value {
    json!({
        "label": race.label, "distance": analysis.distance, "course": analysis.course,
        "courseStatus": match source {
            CourseSource::Detected => "detected",
            CourseSource::Guessed => "guessed",
            CourseSource::Fallback => "fallback",
            CourseSource::Unknown => "none",
        },
        "available": available_courses(analysis.distance),
        "seed": race.random_seed, "type": race.race_type, "condition": race.details.condition,
        "lane": race.lane_distance_max, "player": race.player, "version": race.writer_version,
        "sim": sim(race),
        "other": spans(&analysis.race_spans),
        "warnings": spans(&analysis.warning_spans),
        "modes": spans(&analysis.mode_spans),
        "laneLoss": analysis.lane_loss.as_ref().and_then(|l| l.last()),
        "lottery": analysis.lottery.as_ref().map(|l| json!({
            "base": l.base,
            "sections": l.sections.iter().map(|s| s.iter().sum::<f64>()).collect::<Vec<_>>(),
            "rushed": l.rushed.iter().flatten().map(|r| json!([
                r.wisdom, r.roll, r.modifier, r.threshold, r.section,
            ])).collect::<Value>(),
            "skills": l.skills.iter().map(|m| sorted(m.iter().map(|(id, r)| json!([
                id,
                match r.outcome {
                    Outcome::WonAndFired => "WON_AND_FIRED",
                    Outcome::WonNotTriggered => "WON_NOT_TRIGGERED",
                    Outcome::Failed => "LOTTERY_FAILED",
                    Outcome::GuaranteedFired => "GUARANTEED_FIRED",
                    Outcome::GuaranteedNotTriggered => "GUARANTEED_NOT_TRIGGERED",
                },
                r.roll, r.chance, r.triggered_by_564, r.retriggered,
            ])).collect())).collect::<Value>(),
        })),
        "rows": rows(race, analysis),
    })
}

/// Puts lists whose order carries no meaning into our order.
fn normalize(mut theirs: Value) -> Value {
    let sort = |value: &mut Value| {
        if let Some(list) = value.as_array_mut() {
            *value = sorted(std::mem::take(list));
        }
    };
    for row in theirs["rows"].as_array_mut().unwrap() {
        sort(&mut row["events"]);
        sort(&mut row["impacts"]);
        // The site looks icons up when drawing, so skills have none here.
        for event in row["events"].as_array_mut().unwrap() {
            let segments = event[8].as_array().unwrap().clone();
            match (segments.first(), segments.last()) {
                // Modes leave the overall start and end at zero.
                (Some(first), Some(last)) => {
                    (event[4], event[5]) = (first[0].clone(), last[1].clone());
                }
                _ => event[8] = json!([[event[4], event[5]]]),
            }
        }
    }
    if let Some(lists) = theirs["lottery"]["skills"].as_array_mut() {
        lists.iter_mut().for_each(sort);
    }
    // Shown as names instead of raw values.
    theirs.as_object_mut().unwrap().retain(|key, _| key != "weather" && key != "season");
    theirs
}

#[test]
fn matches_hakuraku() {
    let dir = std::env::var_os("FURLONG_GOLDEN")
        .map_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden"), PathBuf::from);
    let mut inputs: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.to_string_lossy().ends_with(".input.gz"))
        .collect();
    inputs.sort();
    assert!(!inputs.is_empty(), "no golden files in {}", dir.display());
    let (mut races, mut found) = (0, Vec::new());
    for input in &inputs {
        let name = input.file_name().unwrap().to_string_lossy().replace(".input.gz", "");
        let expected: Vec<Value> =
            serde_json::from_str(&load(&input.with_file_name(format!("{name}.expected.gz")))).unwrap();
        let parsed = match parse_race_file(&load(input), &format!("{name}.json")) {
            Ok(parsed) => parsed,
            Err(error) => {
                found.push(format!("{name}: {error}"));
                continue;
            }
        };
        assert_eq!(parsed.len(), expected.len(), "{name}: number of races");
        for (i, (race, theirs)) in parsed.iter().zip(expected).enumerate() {
            let (analysis, source) = analyse_auto(race, NOW);
            let mut diff = Diff { race: format!("{name}#{i}"), found: Vec::new() };
            let mut ours = ours(race, &analysis, source);
            for row in ours["rows"].as_array_mut().unwrap() {
                for event in row["events"].as_array_mut().unwrap() {
                    if event[0] != -1 {
                        event[7] = Value::Null;
                    }
                }
            }
            diff.check("", &ours, &normalize(theirs));
            races += 1;
            found.extend(diff.found);
        }
    }
    // One example of each kind of difference says more than a long list.
    let kind = |text: &String| -> String {
        text.lines().next().unwrap().chars().filter(|c| !c.is_ascii_digit()).collect()
    };
    let mut kinds = std::collections::BTreeMap::new();
    for text in &found {
        kinds.entry(kind(text)).or_insert((0, text)).0 += 1;
    }
    let shown: Vec<_> = kinds.values().map(|(n, text)| format!("{n}x e.g. {text}")).collect();
    let shown = shown.join("\n");
    assert!(found.is_empty(), "{} differences in {races} races:\n{shown}", found.len());
    println!("{races} races match");
}
