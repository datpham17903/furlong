//! Draws the interface without a GPU and writes PNG files, to check the layout
//! outside the game.
//!
//! `cargo run --profile preview -p furlong-ui --example screenshots -- <output folder> [filter]`

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use egui::epaint::{ImageData, Primitive, Vertex};
use egui::{pos2, vec2, Color32, Context, Event, PointerButton, Pos2, RawInput, Rect, TextureId};
use furlong_ui::{App, Clock, Platform, Tab};
use serde_json::Value;

struct Texture {
    width: usize,
    height: usize,
    pixels: Vec<Color32>,
}

impl Texture {
    fn sample(&self, uv: Pos2) -> [f32; 4] {
        let clamp = |v: f32, size: usize| v.clamp(0.0, size as f32 - 1.0);
        let x = clamp(uv.x * self.width as f32 - 0.5, self.width);
        let y = clamp(uv.y * self.height as f32 - 0.5, self.height);
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.width - 1), (y0 + 1).min(self.height - 1));
        let (fx, fy) = (x.fract(), y.fract());
        let at = |x: usize, y: usize| self.pixels[y * self.width + x].to_array().map(f32::from);
        let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
        std::array::from_fn(|i| {
            let top = a[i] + (b[i] - a[i]) * fx;
            let bottom = c[i] + (d[i] - c[i]) * fx;
            top + (bottom - top) * fy
        })
    }
}

struct Screen {
    ctx: Context,
    size: [usize; 2],
    ppp: f32,
    time: f64,
    textures: HashMap<TextureId, Texture>,
    pixels: Vec<[f32; 3]>,
    /// Something like a race track behind the interface.
    backdrop: bool,
}

impl Screen {
    fn new(size: [usize; 2], ppp: f32) -> Self {
        Self {
            ctx: Context::default(),
            size,
            ppp,
            time: 0.0,
            textures: HashMap::new(),
            pixels: Vec::new(),
            backdrop: false,
        }
    }

    fn frame(&mut self, app: &mut App, events: Vec<Event>, render: bool) {
        let ppp = self.ppp * app.settings().ui_scale;
        self.time += 1.0 / 30.0;
        app.poll();
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(
                pos2(0.0, 0.0),
                vec2(self.size[0] as f32, self.size[1] as f32) / ppp,
            )),
            time: Some(self.time),
            events,
            focused: true,
            ..RawInput::default()
        };
        let viewport = input.viewports.get_mut(&input.viewport_id).unwrap();
        viewport.native_pixels_per_point = Some(ppp);
        let output = self.ctx.run_ui(input, |ui| app.show(ui.ctx()));
        for (id, delta) in &output.textures_delta.set {
            let ImageData::Color(image) = &delta.image;
            let [width, height] = image.size;
            match delta.pos {
                None => {
                    let pixels = image.pixels.clone();
                    self.textures.insert(*id, Texture { width, height, pixels });
                }
                Some([x, y]) => {
                    let texture = self.textures.get_mut(id).unwrap();
                    for row in 0..height {
                        let to = (y + row) * texture.width + x;
                        texture.pixels[to..to + width]
                            .copy_from_slice(&image.pixels[row * width..(row + 1) * width]);
                    }
                }
            }
        }
        if render {
            self.render(self.ctx.tessellate(output.shapes, output.pixels_per_point), output.pixels_per_point);
        }
        for id in output.textures_delta.free {
            self.textures.remove(&id);
        }
    }

    fn render(&mut self, primitives: Vec<egui::ClippedPrimitive>, ppp: f32) {
        // Stands in for the game behind the window.
        self.pixels = vec![[96.0, 128.0, 96.0]; self.size[0] * self.size[1]];
        if self.backdrop {
            let [width, height] = self.size.map(|side| side as f32);
            for (i, pixel) in self.pixels.iter_mut().enumerate() {
                *pixel = track((i % self.size[0]) as f32 / width, (i / self.size[0]) as f32 / height);
            }
        }
        for primitive in primitives {
            let Primitive::Mesh(mesh) = &primitive.primitive else { continue };
            let Some(texture) = self.textures.get(&mesh.texture_id) else {
                panic!("a shape uses an unknown texture");
            };
            let clip = primitive.clip_rect;
            let limit = |v: f32, max: usize| (v * ppp).round().clamp(0.0, max as f32) as usize;
            let clip = [
                limit(clip.min.x, self.size[0]),
                limit(clip.min.y, self.size[1]),
                limit(clip.max.x, self.size[0]),
                limit(clip.max.y, self.size[1]),
            ];
            for t in mesh.indices.as_chunks::<3>().0 {
                let v: [&Vertex; 3] = std::array::from_fn(|i| &mesh.vertices[t[i] as usize]);
                triangle(&mut self.pixels, self.size[0], clip, v, texture, ppp);
            }
        }
    }

    fn save(&self, path: &Path) {
        let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        let mut encoder = png::Encoder::new(file, self.size[0] as u32, self.size[1] as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let bytes: Vec<u8> =
            self.pixels.iter().flatten().map(|v| v.round().clamp(0.0, 255.0) as u8).collect();
        encoder.write_header().unwrap().write_image_data(&bytes).unwrap();
        println!("{}", path.display());
    }
}

/// Sky, trees, a white rail and mown turf.
fn track(x: f32, y: f32) -> [f32; 3] {
    let shade = |color: [f32; 3], amount: f32| color.map(|c| c * amount);
    match y {
        y if y < 0.30 => shade([150.0, 200.0, 245.0], 0.85 + y * 0.5),
        y if y < 0.36 + 0.02 * (x * 37.0).sin().abs() => [62.0, 104.0, 66.0],
        y if (0.44..0.452).contains(&y) => [235.0, 238.0, 240.0],
        y => {
            let stripe = ((x - 0.5) / (y - 0.2) * 5.0).floor() as i32 % 2 == 0;
            shade([112.0, 172.0, 78.0], if stripe { 1.0 } else { 0.92 } - (y - 0.4) * 0.15)
        }
    }
}

fn triangle(
    pixels: &mut [[f32; 3]],
    width: usize,
    clip: [usize; 4],
    v: [&Vertex; 3],
    texture: &Texture,
    ppp: f32,
) {
    let p = v.map(|v| (v.pos.to_vec2() * ppp).to_pos2());
    let edge = |a: Pos2, b: Pos2, c: Pos2| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    let area = edge(p[0], p[1], p[2]);
    if area == 0.0 {
        return;
    }
    let low = |f: fn(&Pos2) -> f32| p.iter().map(f).fold(f32::MAX, f32::min).floor().max(0.0) as usize;
    let high = |f: fn(&Pos2) -> f32| p.iter().map(f).fold(0.0, f32::max).ceil() as usize;
    // The top-left rule keeps shared edges from being drawn twice.
    let owns = |a: Pos2, b: Pos2| {
        let (dx, dy) = if area > 0.0 { (b.x - a.x, b.y - a.y) } else { (a.x - b.x, a.y - b.y) };
        dy < 0.0 || (dy == 0.0 && dx > 0.0)
    };
    let owned = [owns(p[1], p[2]), owns(p[2], p[0]), owns(p[0], p[1])];
    for y in low(|p| p.y).max(clip[1])..high(|p| p.y).min(clip[3]) {
        for x in low(|p| p.x).max(clip[0])..high(|p| p.x).min(clip[2]) {
            let at = pos2(x as f32 + 0.5, y as f32 + 0.5);
            let w = [edge(p[1], p[2], at), edge(p[2], p[0], at), edge(p[0], p[1], at)]
                .map(|w| w / area);
            if (0..3).any(|i| w[i] < 0.0 || (w[i] == 0.0 && !owned[i])) {
                continue;
            }
            let uv = |f: fn(&Vertex) -> f32| w[0] * f(v[0]) + w[1] * f(v[1]) + w[2] * f(v[2]);
            let texel = texture.sample(pos2(uv(|v| v.uv.x), uv(|v| v.uv.y)));
            let color: [f32; 4] = std::array::from_fn(|i| {
                let c = (0..3).map(|k| w[k] * f32::from(v[k].color.to_array()[i])).sum::<f32>();
                c * texel[i] / 255.0
            });
            let below = &mut pixels[y * width + x];
            for i in 0..3 {
                below[i] = color[i] + below[i] * (1.0 - color[3] / 255.0);
            }
        }
    }
}

fn platform(name: &str) -> Platform {
    if name.starts_with("phone") { Platform::Phone } else { Platform::Desktop }
}

/// Pixels per point.
fn density(name: &str) -> f32 {
    if name.starts_with("phone") { 1.5 } else { 1.0 }
}

struct Shot {
    name: &'static str,
    race: &'static str,
    size: [usize; 2],
    tab: Tab,
    prepare: fn(&mut App),
    /// Pointer position in points, and whether to click there first.
    pointer: Option<(f32, f32, bool)>,
}

fn unpack(folder: &Path) {
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/../core/tests/golden");
    std::fs::create_dir_all(folder.join("Room match")).unwrap();
    std::fs::create_dir_all(folder.join("Team trials")).unwrap();
    for item in std::fs::read_dir(source).unwrap() {
        let path = item.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let Some(name) = name.strip_suffix(".input.gz") else { continue };
        let mut text = String::new();
        let file = std::fs::File::open(&path).unwrap();
        flate2::read::GzDecoder::new(file).read_to_string(&mut text).unwrap();
        let kind = if name.starts_with("teams") { "Team trials" } else { "Room match" };
        std::fs::write(folder.join(kind).join(format!("{name}.json")), text).unwrap();
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let output = PathBuf::from(args.next().expect("output folder"));
    let filter = args.next().unwrap_or_default();
    std::fs::create_dir_all(&output).unwrap();
    let work = output.join("work");
    unpack(&work);
    std::env::set_var("SystemRoot", args.next().unwrap_or_default());

    const WIDE: [usize; 2] = [1280, 860];
    const TALL: [usize; 2] = [608, 1080];
    /// 20:9 with 480 points across, at one and a half pixels per point.
    const PHONE: [usize; 2] = [720, 1600];
    const PHONE_WIDE: [usize; 2] = [1600, 720];
    let nothing: fn(&mut App) = |_| {};
    let shots = [
        Shot { name: "results", race: "room_17", size: WIDE, tab: Tab::Results, prepare: nothing, pointer: None },
        Shot { name: "results-details", race: "room_17", size: WIDE, tab: Tab::Results, prepare: |a| a.expand_first_row(false), pointer: None },
        Shot { name: "results-tall", race: "room_17", size: TALL, tab: Tab::Results, prepare: nothing, pointer: None },
        Shot { name: "results-details-tall", race: "act_18", size: TALL, tab: Tab::Results, prepare: |a| a.expand_first_row(false), pointer: None },
        Shot { name: "spurt-tooltip", race: "room_17", size: WIDE, tab: Tab::Results, prepare: nothing, pointer: Some((620.0, 290.0, false)) },
        Shot { name: "team-trials", race: "teams_21", size: WIDE, tab: Tab::Results, prepare: |a| a.select_race(1), pointer: None },
        Shot { name: "breakdown", race: "room_17", size: WIDE, tab: Tab::Results, prepare: |a| a.expand_first_row(true), pointer: Some((500.0, 420.0, false)) },
        Shot { name: "breakdown-tall", race: "room_17", size: TALL, tab: Tab::Results, prepare: |a| a.expand_first_row(true), pointer: None },
        Shot { name: "replay", race: "room_17", size: WIDE, tab: Tab::Replay, prepare: |a| a.seek_replay(30.0), pointer: None },
        Shot { name: "replay-start", race: "act_18", size: WIDE, tab: Tab::Replay, prepare: |a| {
            a.seek_replay(12.0);
            a.set_settings(|s| {
                s.replay.position_keep = true;
                s.replay.heuristics = true;
                s.replay.speed = true;
                s.replay.acceleration = true;
                s.replay.skill_timers = true;
                s.replay.course_map = true;
            });
        }, pointer: Some((900.0, 600.0, false)) },
        Shot { name: "replay-tall", race: "room_17", size: TALL, tab: Tab::Replay, prepare: |a| {
            a.seek_replay(75.0);
            a.set_settings(|s| s.replay.course_map = true);
        }, pointer: None },
        Shot { name: "graphs", race: "room_17", size: WIDE, tab: Tab::Graphs, prepare: nothing, pointer: Some((700.0, 450.0, false)) },
        Shot { name: "graphs-tall", race: "act_18", size: TALL, tab: Tab::Graphs, prepare: nothing, pointer: None },
        Shot { name: "races", race: "room_17", size: WIDE, tab: Tab::Races, prepare: nothing, pointer: Some((400.0, 250.0, false)) },
        Shot { name: "settings", race: "room_17", size: WIDE, tab: Tab::Settings, prepare: nothing, pointer: None },
        Shot { name: "phone-results", race: "room_17", size: PHONE, tab: Tab::Results, prepare: nothing, pointer: None },
        Shot { name: "phone-details", race: "act_18", size: PHONE, tab: Tab::Results, prepare: |a| a.expand_first_row(false), pointer: None },
        Shot { name: "phone-breakdown", race: "room_17", size: PHONE, tab: Tab::Results, prepare: |a| a.expand_first_row(true), pointer: None },
        Shot { name: "phone-replay", race: "act_18", size: PHONE, tab: Tab::Replay, prepare: |a| a.seek_replay(40.0), pointer: None },
        Shot { name: "phone-graphs", race: "room_17", size: PHONE, tab: Tab::Graphs, prepare: nothing, pointer: None },
        Shot { name: "phone-races", race: "room_17", size: PHONE, tab: Tab::Races, prepare: nothing, pointer: None },
        Shot { name: "phone-settings", race: "room_17", size: PHONE, tab: Tab::Settings, prepare: nothing, pointer: None },
        Shot { name: "phone-wide-results", race: "room_17", size: PHONE_WIDE, tab: Tab::Results, prepare: nothing, pointer: None },
        Shot { name: "scaled", race: "room_17", size: [1920, 1080], tab: Tab::Results, prepare: |a| a.set_settings(|s| s.ui_scale = 1.5), pointer: None },
    ];
    let live = [
        Live { name: "live-early", race: "act_18", size: WIDE, time: 9.0, own: &[2], prepare: nothing },
        Live { name: "live-middle", race: "room_17", size: WIDE, time: 34.0, own: &[0, 3, 5], prepare: nothing },
        Live { name: "live-spurt", race: "act_19", size: [1600, 900], time: 95.0, own: &[2], prepare: nothing },
        Live { name: "live-finish", race: "room_17", size: WIDE, time: 78.6, own: &[1], prepare: nothing },
        Live { name: "live-tall", race: "act_18", size: TALL, time: 41.0, own: &[2], prepare: nothing },
        Live { name: "live-small", race: "act_18", size: WIDE, time: 41.0, own: &[2], prepare: |a| a.set_settings(|s| {
            s.hud.hp = false;
            s.hud.gap = false;
            s.hud.size = 0.8;
            s.hud.opacity = 0.4;
        }) },
        Live { name: "phone-live", race: "act_18", size: PHONE, time: 41.0, own: &[2], prepare: nothing },
        Live { name: "phone-live-wide", race: "act_18", size: PHONE_WIDE, time: 41.0, own: &[2], prepare: nothing },
        Live { name: "live-arrange", race: "room_17", size: WIDE, time: 34.0, own: &[0], prepare: App::arrange_hud },
    ];
    // One thread per picture.
    std::thread::scope(|scope| {
        for shot in live.iter().filter(|s| s.name.contains(&filter)) {
            let (work, output) = (&work, &output);
            scope.spawn(move || follow(shot, work, output));
        }
        for shot in shots.iter().filter(|s| s.name.contains(&filter)) {
            let (work, output) = (&work, &output);
            scope.spawn(move || take(shot, work, output));
        }
    });
}

/// The overlay in the middle of a race.
struct Live {
    name: &'static str,
    race: &'static str,
    size: [usize; 2],
    time: f64,
    /// Runners of the player.
    own: &'static [usize],
    prepare: fn(&mut App),
}

fn follow(shot: &Live, work: &Path, output: &Path) {
    let own = output.join("settings").join(shot.name);
    let _ = std::fs::remove_dir_all(&own);
    std::fs::create_dir_all(&own).unwrap();
    let mut app = App::new(own, platform(shot.name));
    let text = std::fs::read(work.join(format!("Room match/{}.json", shot.race))).unwrap();
    let mut race: Value = serde_json::from_slice(&text).unwrap();
    let members: Vec<Value> =
        shot.own.iter().map(|i| serde_json::json!({ "horseIndex": i })).collect();
    let root = if race["race"].is_object() { &mut race["race"] } else { &mut race };
    root["<PlayerTeamMemberArray>k__BackingField"] = members.into();
    app.start_race(std::sync::Arc::new(race));
    let mut screen = Screen::new(shot.size, density(shot.name));
    screen.backdrop = true;
    let start = std::time::Instant::now();
    // The clock runs, so that rows and labels settle the way they do in a race.
    let mut time = shot.time - 1.0;
    while time < shot.time || start.elapsed().as_secs() < 2 {
        time = (time + 1.0 / 30.0).min(shot.time);
        app.set_clock(Some(Clock { time, racing: Some(true) }));
        screen.frame(&mut app, Vec::new(), false);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    (shot.prepare)(&mut app);
    for _ in 0..20 {
        screen.frame(&mut app, Vec::new(), false);
    }
    screen.frame(&mut app, Vec::new(), true);
    screen.save(&output.join(format!("{}.png", shot.name)));
}

fn take(shot: &Shot, work: &Path, output: &Path) {
    let settings = format!("{{\"race_folder\": {:?}}}", work.display().to_string());
    let own = output.join("settings").join(shot.name);
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join(furlong_ui::settings::FILE_NAME), settings).unwrap();
    let mut app = App::new(own, platform(shot.name));
    app.open = true;
    let kind = if shot.race.starts_with("teams") { "Team trials" } else { "Room match" };
    app.open_file(work.join(kind).join(format!("{}.json", shot.race)));
    let mut screen = Screen::new(shot.size, density(shot.name));
    while app.is_busy() {
        screen.frame(&mut app, Vec::new(), false);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    app.tab = shot.tab;
    (shot.prepare)(&mut app);
    for _ in 0..30 {
        screen.frame(&mut app, Vec::new(), false);
    }
    if let Some((x, y, click)) = shot.pointer {
        let pos = pos2(x, y);
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        screen.frame(&mut app, vec![Event::PointerMoved(pos)], false);
        if click {
            screen.frame(&mut app, vec![button(true)], false);
            screen.frame(&mut app, vec![button(false)], false);
        }
    }
    for _ in 0..20 {
        screen.frame(&mut app, Vec::new(), false);
    }
    screen.frame(&mut app, Vec::new(), true);
    screen.save(&output.join(format!("{}.png", shot.name)));
    }
