//! Embedded images, decoded and scaled on first use.
//!
//! The renderer has no mipmaps, so images are scaled down to the size they are
//! shown at before they are uploaded.

use std::collections::HashMap;
use std::io::Cursor;
use std::time::{Duration, Instant};

use egui::{Color32, ColorImage, Context, Rect, Response, Sense, TextureHandle, TextureOptions, Ui};
use egui::{pos2, vec2};

include!(concat!(env!("OUT_DIR"), "/images.rs"));

/// Time per frame that may go into decoding, so opening the window does not
/// make the game stutter.
const FRAME_BUDGET: Duration = Duration::from_millis(4);

fn find(name: &str) -> Option<&'static [u8]> {
    let at = IMAGES.binary_search_by_key(&name, |(name, _)| name).ok()?;
    Some(IMAGES[at].1)
}

pub fn exists(name: &str) -> bool {
    find(name).is_some()
}

struct Pixels {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
}

fn decode(bytes: &[u8]) -> Option<Pixels> {
    let mut decoder = image_webp::WebPDecoder::new(Cursor::new(bytes)).ok()?;
    let (width, height) = decoder.dimensions();
    let (width, height) = (width as usize, height as usize);
    let mut data = vec![0; decoder.output_buffer_size()?];
    decoder.read_image(&mut data).ok()?;
    let rgba = if decoder.has_alpha() {
        data
    } else {
        data.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect()
    };
    Some(Pixels { width, height, rgba })
}

/// Averages the source pixels that each target pixel covers.
fn scale(source: &Pixels, width: usize, height: usize) -> ColorImage {
    let (sx, sy) = (source.width as f32 / width as f32, source.height as f32 / height as f32);
    let span = |i: usize, step: f32, limit: usize| {
        let (from, to) = (i as f32 * step, ((i + 1) as f32 * step).min(limit as f32));
        (from as usize..(to.ceil() as usize).min(limit)).map(move |at| {
            (at, (to.min((at + 1) as f32) - from.max(at as f32)).max(0.0))
        })
    };
    let mut pixels = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            let (mut color, mut alpha, mut total) = ([0.0f32; 3], 0.0f32, 0.0f32);
            for (row, wy) in span(y, sy, source.height) {
                for (column, wx) in span(x, sx, source.width) {
                    let at = (row * source.width + column) * 4;
                    let pixel = &source.rgba[at..at + 4];
                    let weight = wx * wy;
                    let a = f32::from(pixel[3]) * weight;
                    for (sum, value) in color.iter_mut().zip(pixel) {
                        *sum += f32::from(*value) * a;
                    }
                    alpha += a;
                    total += weight;
                }
            }
            pixels.push(if alpha <= 0.0 {
                Color32::TRANSPARENT
            } else {
                let [r, g, b] = color.map(|c| (c / alpha).round() as u8);
                Color32::from_rgba_unmultiplied(r, g, b, (alpha / total).round() as u8)
            });
        }
    }
    ColorImage::new([width, height], pixels)
}

#[derive(Default)]
pub struct Icons {
    textures: HashMap<(String, u32), Option<TextureHandle>>,
    spent: Duration,
}

impl Icons {
    /// Call once per frame, before drawing.
    pub fn begin_frame(&mut self) {
        self.spent = Duration::ZERO;
    }

    /// The image scaled to fit `size` points. `None` while it waits for its
    /// turn to be decoded, or if there is no such image.
    pub fn get(&mut self, ctx: &Context, name: &str, size: f32) -> Option<TextureHandle> {
        let pixels = (size * ctx.pixels_per_point()).round().clamp(1.0, 1024.0) as u32;
        let key = (name.to_owned(), pixels);
        if let Some(texture) = self.textures.get(&key) {
            return texture.clone();
        }
        let bytes = find(name);
        if bytes.is_some() && self.spent > FRAME_BUDGET {
            ctx.request_repaint();
            return None;
        }
        let start = Instant::now();
        let texture = bytes.and_then(decode).map(|source| {
            let longest = source.width.max(source.height) as f32;
            let factor = (pixels as f32 / longest).min(1.0);
            let fit = |side: usize| ((side as f32 * factor).round() as usize).max(1);
            let image = scale(&source, fit(source.width), fit(source.height));
            ctx.load_texture(name, image, TextureOptions::LINEAR)
        });
        self.spent += start.elapsed();
        self.textures.insert(key, texture.clone());
        texture
    }

    /// Draws the image centred in `rect`, keeping its proportions.
    pub fn paint(&mut self, painter: &egui::Painter, name: &str, rect: Rect, tint: Color32) {
        let Some(texture) = self.get(painter.ctx(), name, rect.width().max(rect.height())) else {
            return;
        };
        let size = texture.size_vec2();
        let factor = (rect.width() / size.x).min(rect.height() / size.y);
        painter.image(
            texture.id(),
            Rect::from_center_size(rect.center(), size * factor),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            tint,
        );
    }

    /// Adds the image as a widget of `size` × `size` points.
    pub fn show(&mut self, ui: &mut Ui, name: &str, size: f32) -> Response {
        let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
        if ui.is_rect_visible(rect) {
            self.paint(ui.painter(), name, rect, Color32::WHITE);
        }
        response
    }
}

pub fn chara(chara_id: i32) -> String {
    format!("chr_icon_{chara_id}")
}

/// Portrait of a trainee card, or the character's icon when there is none.
pub fn portrait(card_id: i32, chara_id: i32) -> String {
    let card = if card_id > 0 { card_id } else { chara_id * 100 + 1 };
    let name = format!("chara_stand_{}_{card:06}", card / 100);
    if exists(&name) { name } else { chara(chara_id) }
}

/// The character's icon, or the portrait if there is no icon.
pub fn face(card_id: i32, chara_id: i32) -> Option<String> {
    [chara(chara_id), portrait(card_id, chara_id)].into_iter().find(|name| exists(name))
}

pub fn skill(icon_id: i32) -> String {
    format!("utx_ico_skill_{icon_id}")
}

pub fn rank(rank_id: i32) -> String {
    format!("utx_ico_statusrank_{:02}", rank_id - 1)
}

pub fn style(style: i32) -> &'static str {
    match style {
        1 => "front",
        2 => "pace",
        3 => "late",
        4 => "end",
        _ => "",
    }
}

pub fn mood(mood: i32) -> &'static str {
    match mood {
        1 => "awful",
        2 => "bad",
        3 => "normal",
        4 => "good",
        5 => "great",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_embedded_image_decodes() {
        for (name, bytes) in IMAGES {
            assert!(decode(bytes).is_some(), "{name}");
        }
    }

    #[test]
    fn scaling_keeps_flat_colors() {
        let source = Pixels { width: 7, height: 5, rgba: [10, 20, 30, 255].repeat(35) };
        let image = scale(&source, 3, 2);
        assert_eq!(image.pixels, vec![Color32::from_rgb(10, 20, 30); 6]);
    }

    #[test]
    fn lookups_find_the_files() {
        for name in ["front", "awful", "blocked", "track_firm"] {
            assert!(exists(name), "{name}");
        }
        assert!(exists(&rank(1)));
        assert!(exists(&chara(1001)));
        assert_eq!(portrait(100_101, 1001), "chara_stand_1001_100101");
        assert_eq!(portrait(0, 1001), "chara_stand_1001_100101");
    }
}
