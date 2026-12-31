//! The plugin runs inside the game, so damaged files must never panic.

use std::io::{Read, Write};
use std::path::Path;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use furlong_core::json::parse_race_file;
use furlong_core::table::analyse_auto;

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn golden(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(name);
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap())
        .read_to_string(&mut text)
        .unwrap();
    text
}

fn inflate(packed: &str) -> Vec<u8> {
    let packed = STANDARD.decode(packed).unwrap();
    let mut out = Vec::new();
    if packed.starts_with(&[0x1f, 0x8b]) {
        flate2::read::GzDecoder::new(&packed[..]).read_to_end(&mut out).unwrap();
    } else {
        flate2::read::ZlibDecoder::new(&packed[..]).read_to_end(&mut out).unwrap();
    }
    out
}

fn deflate(raw: &[u8]) -> String {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(raw).unwrap();
    STANDARD.encode(encoder.finish().unwrap())
}

/// Returns whether the file was accepted.
fn run(text: &str) -> bool {
    match parse_race_file(text, "race.json") {
        Ok(races) => {
            for race in &races {
                analyse_auto(race, 1_781_481_600);
            }
            true
        }
        Err(_) => false,
    }
}

#[test]
fn damaged_replays_do_not_panic() {
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let mut accepted = 0;
    for name in ["api_11.input.gz", "api_14.input.gz"] {
        let mut json: serde_json::Value = serde_json::from_str(&golden(name)).unwrap();
        let raw = inflate(json["race_scenario"].as_str().unwrap());
        for round in 0..150 {
            let mut bytes = raw.clone();
            // Favour the header and the results and events at the end.
            for _ in 0..1 + random.below(12) {
                let at = match random.below(3) {
                    0 => random.below(64),
                    1 => random.below(bytes.len()),
                    _ => bytes.len() - 1 - random.below(1500),
                };
                bytes[at] = match random.below(4) {
                    0 => 0,
                    1 => 0xff,
                    2 => 0x7f,
                    _ => random.next() as u8,
                };
            }
            if round % 5 == 0 {
                bytes.truncate(random.below(bytes.len()));
            }
            json["race_scenario"] = deflate(&bytes).into();
            accepted += usize::from(run(&json.to_string()));
        }
    }
    assert!(accepted > 20, "only {accepted} damaged replays got as far as the analysis");
}

#[test]
fn damaged_json_does_not_panic() {
    let mut random = Random(0x1234_5678_9abc_def1);
    for name in ["act_18.input.gz", "compact_15.input.gz", "teams_21.input.gz", "legacy_20.input.gz"] {
        let text = golden(name);
        for _ in 0..40 {
            let mut bytes = text.clone().into_bytes();
            for _ in 0..1 + random.below(6) {
                let at = random.below(bytes.len());
                bytes[at] = b"0-9\"{}[],:.e "[random.below(13)];
            }
            run(&String::from_utf8_lossy(&bytes));
        }
        run(&text[..text.len() / 2]);
    }
    for text in ["", "[]", "{}", "null", "[1]\nabc", r#"{"raceHorse":[]}"#] {
        assert!(!run(text));
    }
}

/// Values that are valid JSON but make no sense.
#[test]
fn absurd_values_do_not_panic() {
    let mut random = Random(42);
    let original: serde_json::Value = serde_json::from_str(&golden("api_13.input.gz")).unwrap();
    let odd = ["null", "-1", "0", "1e300", "2147483648", "\"x\"", "[]", "{}", "99", "true"];
    for _ in 0..150 {
        let mut json = original.clone();
        let horses = json["race_horse_data_array"].as_array_mut().unwrap();
        let count = horses.len();
        let horse = horses[random.below(count)].as_object_mut().unwrap();
        for _ in 0..3 {
            let key = horse.keys().nth(random.below(horse.len())).unwrap().clone();
            horse[&key] = serde_json::from_str(odd[random.below(odd.len())]).unwrap();
        }
        json["random_seed"] = serde_json::from_str(odd[random.below(odd.len())]).unwrap();
        json["ground_condition"] = serde_json::from_str(odd[random.below(odd.len())]).unwrap();
        run(&json.to_string());
    }
}
