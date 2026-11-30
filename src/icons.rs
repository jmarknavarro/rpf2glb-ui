//! Font Awesome 6 Free (Solid) icons, embedded as a fallback font so they can be used inline
//! in any label: `format!("{} Open", icons::FOLDER_OPEN)`.
//! Font licence: SIL OFL 1.1 (assets/fonts/LICENSE-FontAwesome.txt).

use eframe::egui;

pub const FOLDER_OPEN: &str = "\u{f07c}";
pub const KEY: &str = "\u{f084}";
pub const FILE_EXPORT: &str = "\u{f56e}";
pub const LAYER_GROUP: &str = "\u{f5fd}";
pub const ROTATE_LEFT: &str = "\u{f2ea}";
pub const DRAW_POLYGON: &str = "\u{f5ee}";
pub const IMAGE: &str = "\u{f03e}";
pub const GRIP_LINES: &str = "\u{f7a4}";
pub const LIGHTBULB: &str = "\u{f0eb}";
pub const CIRCLE_HALF: &str = "\u{f042}";
pub const SLIDERS: &str = "\u{f1de}";
pub const CAR: &str = "\u{f1b9}";
pub const PALETTE: &str = "\u{f53f}";
pub const WRENCH: &str = "\u{f0ad}";
pub const PUZZLE: &str = "\u{f12e}";
pub const GAUGE: &str = "\u{f625}";
pub const FOLDER_TREE: &str = "\u{f0e8}"; // sitemap (f802 is shadowed by Ubuntu's private-use glyphs)
pub const SEARCH: &str = "\u{f0b0}"; // filter funnel (f002 renders as an "fl" ligature in Ubuntu)
pub const CLOUD_UP: &str = "\u{f0ee}";
pub const CHART: &str = "\u{f080}";
pub const TERMINAL: &str = "\u{f120}";
pub const WAND: &str = "\u{e2ca}";
pub const XMARK: &str = "\u{f00d}";
pub const FLOPPY: &str = "\u{f0c7}";
pub const BOOKMARK: &str = "\u{f02e}";
pub const TRASH: &str = "\u{f1f8}";
pub const UPLOAD: &str = "\u{f093}";
pub const DOWNLOAD: &str = "\u{f019}";
pub const CHEVRON_DOWN: &str = "\u{f078}";
pub const CHEVRON_RIGHT: &str = "\u{f054}";
pub const CHEVRON_LEFT: &str = "\u{f053}";
pub const GEAR: &str = "\u{f013}";
pub const BOLT: &str = "\u{f0e7}";
pub const CROSSHAIRS: &str = "\u{f05b}";
pub const ARROWS_MOVE: &str = "\u{f047}";
pub const CIRCLE_CHECK: &str = "\u{f058}";
pub const CIRCLE_XMARK: &str = "\u{f057}";
pub const COPY: &str = "\u{f0c5}";
pub const BROOM: &str = "\u{f51a}";
pub const TRIANGLE_WARN: &str = "\u{f071}";
pub const CIRCLE_INFO: &str = "\u{f05a}";
pub const PERSON: &str = "\u{f183}";

static FA_SOLID: &[u8] = include_bytes!("../assets/fonts/fa-solid-900.ttf");

/// Register Font Awesome as a fallback for the proportional and monospace families.
pub fn install(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "fa-solid".into(),
        std::sync::Arc::new(egui::FontData::from_static(FA_SOLID).tweak(egui::FontTweak { scale: 0.88, y_offset_factor: 0.04, ..Default::default() })),
    );
    for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts.families.entry(fam).or_default().push("fa-solid".into());
    }
    ctx.set_fonts(fonts);
}
