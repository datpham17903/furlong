//! Colors, fonts and small text helpers.

use std::sync::OnceLock;

use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
use egui::{
    Align2, Color32, Context, CornerRadius, FontData, FontFamily, FontId, Margin, Painter, Pos2,
    Rect, RichText, Stroke, TextStyle, Theme, Visuals,
};

pub const BACKGROUND: Color32 = Color32::from_rgb(18, 22, 29);
pub const PANEL: Color32 = Color32::from_rgb(25, 30, 39);
pub const RAISED: Color32 = Color32::from_rgb(34, 41, 53);
pub const HOVER: Color32 = Color32::from_rgb(41, 50, 65);
pub const BORDER: Color32 = Color32::from_rgb(50, 60, 76);
pub const TEXT: Color32 = Color32::from_rgb(231, 235, 241);
pub const MUTED: Color32 = Color32::from_rgb(160, 170, 185);
pub const ACCENT: Color32 = Color32::from_rgb(86, 156, 255);
pub const SELECTED: Color32 = Color32::from_rgb(38, 72, 124);
pub const GOOD: Color32 = Color32::from_rgb(112, 200, 120);
pub const WARNING: Color32 = Color32::from_rgb(245, 188, 66);
pub const BAD: Color32 = Color32::from_rgb(255, 128, 122);
pub const GOLD: Color32 = Color32::from_rgb(251, 191, 36);

pub const TEAMS: [Color32; 12] = [
    Color32::from_rgb(0x25, 0x63, 0xEB),
    Color32::from_rgb(0x16, 0xA3, 0x4A),
    Color32::from_rgb(0xDC, 0x26, 0x26),
    Color32::from_rgb(0x93, 0x33, 0xEA),
    Color32::from_rgb(0xEA, 0x58, 0x0C),
    Color32::from_rgb(0x08, 0x91, 0xB2),
    Color32::from_rgb(0xDB, 0x27, 0x77),
    Color32::from_rgb(0x4F, 0x46, 0xE5),
    Color32::from_rgb(0x05, 0x96, 0x69),
    Color32::from_rgb(0xB4, 0x53, 0x09),
    Color32::from_rgb(0x0E, 0xA5, 0xE9),
    Color32::from_rgb(0xC0, 0x26, 0xD3),
];

/// Colors of the four race phases: early, middle, late, last spurt.
pub const PHASES: [Color32; 4] = [
    Color32::from_rgb(0x3B, 0x82, 0xF6),
    Color32::from_rgb(0x10, 0xB9, 0x81),
    Color32::from_rgb(0xF5, 0x9E, 0x0B),
    Color32::from_rgb(0xEF, 0x44, 0x44),
];

pub fn team(horse: &furlong_core::race::Horse) -> Color32 {
    let index = horse.team_id.map_or(horse.index, |team| team.unsigned_abs() as usize);
    TEAMS[index % TEAMS.len()]
}

pub fn finish(order: i32) -> Color32 {
    match order {
        1 => Color32::from_rgb(255, 214, 74),
        2 => Color32::from_rgb(207, 216, 228),
        3 => Color32::from_rgb(226, 154, 98),
        _ => TEXT,
    }
}

pub fn mix(a: Color32, b: Color32, amount: f32) -> Color32 {
    a.lerp_to_gamma(b, amount.clamp(0.0, 1.0))
}

pub fn alpha(color: Color32, opacity: f32) -> Color32 {
    color.gamma_multiply(opacity)
}

/// Green up to 4 m of delay, yellow around 12 m, red from 20 m.
pub fn spurt_delay(metres: f64) -> Color32 {
    let metres = metres as f32;
    if metres < 12.0 {
        mix(GOOD, WARNING, (metres - 4.0) / 8.0)
    } else {
        mix(WARNING, BAD, (metres - 12.0) / 8.0)
    }
}

const BOLD: &str = "bold";

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(BOLD.into()))
}

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn strong(text: impl Into<String>) -> RichText {
    RichText::new(text).family(FontFamily::Name(BOLD.into())).color(TEXT)
}

pub fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text).color(MUTED)
}

pub fn small(text: impl Into<String>) -> RichText {
    RichText::new(text).small().color(MUTED)
}

/// Paints a single line and returns the area it covers.
pub fn text(
    painter: &Painter,
    at: Pos2,
    align: Align2,
    text: impl ToString,
    font: FontId,
    color: Color32,
) -> Rect {
    painter.text(at, align, text, font, color)
}

/// Like [`text`], shortened with "…" to at most `width`.
pub fn clipped_text(
    painter: &Painter,
    at: Pos2,
    align: Align2,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
) -> Rect {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(1.0));
    let galley = painter.layout_job(job);
    let rect = align.anchor_size(at, galley.size());
    painter.galley(rect.min, galley, color);
    rect
}

/// Fonts that cover Japanese, Chinese and Korean trainer names. Optional: the
/// interface itself only needs the built-in fonts.
struct SystemFont {
    name: &'static str,
    data: Vec<u8>,
    lowest: bool,
    bold: bool,
    /// The file has all weights, and the bold one has to be asked for.
    variable: bool,
}

static SYSTEM_FONTS: OnceLock<Vec<SystemFont>> = OnceLock::new();

/// Reads the fonts ahead of time. They are large, and the first use may be in the
/// middle of a race.
pub fn preload() {
    SYSTEM_FONTS.get_or_init(system_fonts);
}

#[cfg(target_os = "android")]
fn system_fonts() -> Vec<SystemFont> {
    // The first of each line that exists. The last ones cover trainer names.
    let fonts: [(&[&'static str], bool, bool); 3] = [
        (&["Roboto-Regular.ttf"], false, false),
        (&["Roboto-Bold.ttf", "Roboto-Medium.ttf"], false, true),
        (&["NotoSansCJK-Regular.ttc", "NotoSansJP-Regular.otf"], true, false),
    ];
    let folder = std::path::Path::new("/system/fonts");
    let read = |&(names, lowest, bold): &(&[&'static str], bool, bool)| {
        names.iter().find_map(|&name| {
            let data = std::fs::read(folder.join(name)).ok()?;
            Some(SystemFont { name, data, lowest, bold, variable: false })
        })
    };
    let mut found: Vec<SystemFont> = fonts.iter().filter_map(read).collect();
    if !found.iter().any(|font| font.bold) {
        // Newer versions have a single file for all weights.
        if let Ok(data) = std::fs::read(folder.join("Roboto-Regular.ttf")) {
            let name = "Roboto (bold)";
            found.push(SystemFont { name, data, lowest: false, bold: true, variable: true });
        }
    }
    found
}

#[cfg(not(target_os = "android"))]
fn system_fonts() -> Vec<SystemFont> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let read = |names: &[&'static str]| {
        names.iter().find_map(|&name| {
            let path = std::path::Path::new(&root).join("Fonts").join(name);
            Some((name, std::fs::read(path).ok()?))
        })
    };
    let mut out = Vec::new();
    let mut add = |names: &[&'static str], lowest: bool, bold: bool| {
        if let Some((name, data)) = read(names) {
            out.push(SystemFont { name, data, lowest, bold, variable: false });
        }
    };
    add(&["segoeui.ttf"], false, false);
    add(&["seguisb.ttf", "segoeuib.ttf"], false, true);
    for names in [
        &["YuGothM.ttc", "meiryo.ttc", "msgothic.ttc"][..],
        &["msyh.ttc", "simsun.ttc"],
        &["msjh.ttc", "mingliu.ttc"],
        &["malgun.ttf", "gulim.ttc"],
    ] {
        add(names, true, false);
    }
    out
}

/// `touch` makes room for fingers.
pub fn install(ctx: &Context, touch: bool) {
    let mut fonts = egui::FontDefinitions::default();
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    fonts.families.insert(FontFamily::Name(BOLD.into()), fallback);
    ctx.set_fonts(fonts);
    for font in SYSTEM_FONTS.get_or_init(system_fonts) {
        let &SystemFont { name, ref data, lowest, bold, variable } = font;
        let families = match (lowest, bold) {
            (true, _) => vec![FontFamily::Proportional, FontFamily::Name(BOLD.into())],
            (false, true) => vec![FontFamily::Name(BOLD.into())],
            (false, false) => vec![FontFamily::Proportional],
        };
        let families = families
            .into_iter()
            .map(|family| InsertFontFamily {
                family,
                priority: if lowest { FontPriority::Lowest } else { FontPriority::Highest },
            })
            .collect();
        let mut data = FontData::from_static(data);
        if variable {
            data.tweak.coords.push(b"wght", 700.0);
        }
        ctx.add_font(FontInsert::new(name, data, families));
    }

    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, bold(17.0)),
            (TextStyle::Body, regular(13.5)),
            (TextStyle::Button, regular(13.5)),
            (TextStyle::Small, regular(11.5)),
            (TextStyle::Monospace, FontId::monospace(12.5)),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(9.0, 4.0);
        style.spacing.interact_size.y = 24.0;
        style.spacing.tooltip_width = 380.0;
        if touch {
            style.spacing.button_padding = egui::vec2(11.0, 7.0);
            style.spacing.interact_size.y = 32.0;
            style.spacing.icon_width = 20.0;
            style.spacing.icon_width_inner = 13.0;
            style.spacing.slider_rail_height = 10.0;
        }
        style.interaction.tooltip_delay = 0.15;
        style.interaction.selectable_labels = false;
        style.visuals = visuals();
    });
}

fn visuals() -> Visuals {
    let mut v = Visuals::dark();
    let radius = CornerRadius::same(5);
    v.override_text_color = Some(TEXT);
    v.panel_fill = BACKGROUND;
    v.window_fill = BACKGROUND;
    v.window_stroke = Stroke::new(1.0, BORDER);
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = radius;
    v.extreme_bg_color = Color32::from_rgb(12, 15, 20);
    v.faint_bg_color = PANEL;
    v.selection.bg_fill = SELECTED;
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.hyperlink_color = ACCENT;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.noninteractive.corner_radius = radius;
    for (widget, fill, stroke) in [
        (&mut v.widgets.inactive, RAISED, BORDER),
        (&mut v.widgets.hovered, HOVER, ACCENT),
        (&mut v.widgets.active, SELECTED, ACCENT),
        (&mut v.widgets.open, HOVER, BORDER),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0, stroke);
        widget.fg_stroke = Stroke::new(1.0, TEXT);
        widget.corner_radius = radius;
        widget.expansion = 0.0;
    }
    v
}

pub fn panel() -> egui::Frame {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(10))
}
