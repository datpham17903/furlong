//! Generates the table of embedded images from `assets/`.

use std::fmt::Write;
use std::{env, fs, path::Path};

fn main() {
    let assets = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("assets");
    println!("cargo:rerun-if-changed={}", assets.display());
    let mut names: Vec<String> = fs::read_dir(&assets)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.file_name().to_str()?.strip_suffix(".webp")?.to_owned()))
        .collect();
    names.sort();
    // Sorted, so the lookup can use a binary search.
    let mut code = String::from("static IMAGES: &[(&str, &[u8])] = &[\n");
    for name in &names {
        let path = assets.join(format!("{name}.webp"));
        writeln!(code, "    ({name:?}, include_bytes!({path:?})),").unwrap();
    }
    code.push_str("];\n");
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("images.rs"), code).unwrap();
}
