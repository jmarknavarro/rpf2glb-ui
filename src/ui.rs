//! eframe/egui application: toolbar, archive/vehicle explorer, 3D viewport and inspector.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use eframe::egui::{self, Color32, RichText};

use rpf2glb::glb::ExportOptions;
use rpf2glb::optimize::{Detail, TexFormat, WebOptions};
use rpf2glb::scene::{AssetKind, PartCategory, Scene, TextureStatus};
use rpf2glb::paint::{gta_color, Paint};
use rpf2glb::modkit::slot_label;
use rpf2glb::vehicle::{paint_for_set, Extras, LoadOptions};
use rpf2glb::yft::Lod;

use crate::icons as ic;
use crate::tunes::{Tune, TuneStore};
use crate::viewport::{LightingPreset, Viewport3d};
use crate::worker::{ArchiveSummary, Command, Event, Level, Worker};

// Neutral near-black surfaces with hairline borders; a violet → pink → coral → orange
// gradient is reserved for the logo, the primary action and progress.
const BG0: Color32 = Color32::from_rgb(10, 11, 14); // app backdrop
const BG1: Color32 = Color32::from_rgb(17, 18, 22); // cards / panels
const BG2: Color32 = Color32::from_rgb(25, 26, 32); // inputs / inactive widgets
const BG3: Color32 = Color32::from_rgb(36, 37, 46); // hover
const LINE: Color32 = Color32::from_rgb(36, 38, 46); // hairline borders
const VIOLET: Color32 = Color32::from_rgb(139, 92, 246);
const MAGENTA: Color32 = Color32::from_rgb(236, 72, 153);
const CORAL: Color32 = Color32::from_rgb(244, 63, 94);
const SUNSET: Color32 = Color32::from_rgb(251, 146, 60);
const TEXT: Color32 = Color32::from_rgb(236, 237, 242);
const ACCENT: Color32 = Color32::from_rgb(240, 82, 156);
const OK: Color32 = Color32::from_rgb(52, 211, 153);
const WARN: Color32 = Color32::from_rgb(251, 191, 36);
const ERR: Color32 = Color32::from_rgb(248, 92, 112);
const DIM: Color32 = Color32::from_rgb(140, 143, 156);
const GRADIENT: [Color32; 4] = [VIOLET, MAGENTA, CORAL, SUNSET];

fn lerp_color(stops: &[Color32], t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0) * (stops.len() - 1) as f32;
    let i = (t.floor() as usize).min(stops.len() - 2);
    let f = t - i as f32;
    let (a, b) = (stops[i], stops[i + 1]);
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * f).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// Rounded pill filled with a horizontal gradient: one mesh whose top/bottom edges follow
/// the pill outline, so the caps are smooth and nothing overlaps.
fn paint_gradient_pill(painter: &egui::Painter, rect: egui::Rect, stops: &[Color32], alpha: u8) {
    let r = rect.height() * 0.5;
    let (cy, n) = (rect.center().y, 64);
    let mut mesh = egui::Mesh::default();
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let x = rect.left() + rect.width() * t;
        // Half-height of the pill at this x (circular caps).
        let dx = if x < rect.left() + r { rect.left() + r - x } else if x > rect.right() - r { x - (rect.right() - r) } else { 0.0 };
        let h = (r * r - dx * dx).max(0.0).sqrt();
        let c = lerp_color(stops, t).gamma_multiply(alpha as f32 / 255.0);
        mesh.colored_vertex(egui::pos2(x, cy - h), c);
        mesh.colored_vertex(egui::pos2(x, cy + h), c);
        if i > 0 {
            let k = i as u32 * 2;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k + 1, k);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}


// ---------------------------------------------------------------------------------------------
// Micro-animation helpers (egui animates these values over time and repaints only while moving)
// ---------------------------------------------------------------------------------------------

/// 0→1 hover/active progress for a widget, eased.
fn anim_t(ui: &egui::Ui, id: egui::Id, on: bool, secs: f32) -> f32 {
    let t = ui.ctx().animate_bool_with_time(id, on, secs);
    // ease-out cubic
    1.0 - (1.0 - t).powi(3)
}

/// Animate any float toward `target`.
fn anim_v(ui: &egui::Ui, id: egui::Id, target: f32, secs: f32) -> f32 {
    ui.ctx().animate_value_with_time(id, target, secs)
}

/// Linear blend of two colours (including alpha).
fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()), m(a.a(), b.a()))
}

const ON_FILL: Color32 = Color32::from_rgb(40, 32, 66);
const ON_STROKE: Color32 = Color32::from_rgb(86, 64, 150);
const ON_ICON: Color32 = Color32::from_rgb(200, 180, 255);

/// Primary call-to-action: gradient pill that brightens and lifts on hover, presses on click.
fn gradient_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(13.5), Color32::WHITE);
    let size = egui::vec2(galley.size().x + 28.0, 30.0);
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    if enabled {
        let h = anim_t(ui, resp.id.with("h"), resp.hovered(), 0.16);
        let d = anim_t(ui, resp.id.with("d"), resp.is_pointer_button_down_on(), 0.08);
        let lift = h * 1.5 - d * 1.5;
        let r = rect.translate(egui::vec2(0.0, -lift)).shrink(d * 0.8);
        // Soft glow under the pill on hover.
        if h > 0.01 {
            ui.painter().rect_filled(r.expand(3.0 * h).translate(egui::vec2(0.0, 2.0)), r.height(), MAGENTA.gamma_multiply(0.18 * h));
        }
        paint_gradient_pill(ui.painter(), r, &[VIOLET, MAGENTA, CORAL], (215.0 + 40.0 * h) as u8);
        ui.painter().galley(r.center() - galley.size() * 0.5, galley, Color32::WHITE);
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        ui.painter().rect_filled(rect, rect.height() * 0.5, BG2);
        let g = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(13.5), DIM);
        ui.painter().galley(rect.center() - g.size() * 0.5, g, DIM);
        resp
    }
}

const LABEL_W: f32 = 92.0;

/// Collapsible section header: icon · TITLE · count, rotating chevron, hairline above.
/// Open state persists across frames and restarts.
fn section_header(ui: &mut egui::Ui, key: &str, icon: &str, title: &str, count: Option<usize>, default_open: bool, first: bool) -> bool {
    let id = egui::Id::unique(("sidebar_section", key));
    let mut open = ui.data_mut(|d| *d.get_persisted_mut_or(id, default_open));
    if !first {
        ui.add_space(6.0);
        let y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), y, egui::Stroke::new(1.0, LINE));
        ui.add_space(8.0);
    }
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_persisted(id, open));
    }
    let h = anim_t(ui, id.with("h"), resp.hovered(), 0.14);
    let o = anim_t(ui, id.with("o"), open, 0.18);
    let p = ui.painter();
    let fg = mix(Color32::from_rgb(170, 173, 186), Color32::WHITE, h);
    let cy = rect.center().y;
    p.text(egui::pos2(rect.left() + 2.0 + h * 1.5, cy), egui::Align2::LEFT_CENTER, icon, egui::FontId::proportional(12.5), mix(DIM, ACCENT, h));
    let g = p.layout_no_wrap(title.to_uppercase(), egui::FontId::proportional(11.5), fg);
    let tx = rect.left() + 24.0;
    let tw = g.size().x;
    p.galley(egui::pos2(tx, cy - g.size().y * 0.5), g, fg);
    if let Some(n) = count {
        let cg = p.layout_no_wrap(n.to_string(), egui::FontId::proportional(10.5), DIM);
        let pill = egui::Rect::from_min_size(egui::pos2(tx + tw + 8.0, cy - 9.0), egui::vec2(cg.size().x + 12.0, 18.0));
        p.rect_filled(pill, 9.0, mix(BG2, BG3, h));
        p.galley(pill.center() - cg.size() * 0.5, cg, DIM);
    }
    // Chevron rotates from ▸ (closed) to ▾ (open).
    let c = egui::pos2(rect.right() - 10.0, cy);
    let ang = (1.0 - o) * -std::f32::consts::FRAC_PI_2;
    let rot = |x: f32, y: f32| c + egui::vec2(x * ang.cos() - y * ang.sin(), x * ang.sin() + y * ang.cos());
    let st = egui::Stroke::new(1.6, mix(DIM, Color32::WHITE, h));
    p.line_segment([rot(-4.0, -2.0), rot(0.0, 2.0)], st);
    p.line_segment([rot(0.0, 2.0), rot(4.0, -2.0)], st);
    if open {
        ui.add_space(2.0);
    }
    open
}

/// Small inline disclosure toggle (e.g. "Advanced").
fn disclosure(ui: &mut egui::Ui, key: &str, label: &str) -> bool {
    let id = egui::Id::unique(("disclosure", key));
    let mut open = ui.data_mut(|d| *d.get_persisted_mut_or(id, false));
    let chev = if open { ic::CHEVRON_DOWN } else { ic::CHEVRON_RIGHT };
    let r = ui
        .add(egui::Button::new(RichText::new(format!("{label}  {chev}")).size(12.5).color(DIM)).frame(false))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if r.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_persisted(id, open));
    }
    open
}

/// Two-column row: fixed-width muted label, control fills the rest.
fn field_row<R>(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(LABEL_W, 28.0), egui::Sense::hover());
        ui.painter().text(egui::pos2(r.left(), r.center().y), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(13.0), DIM);
        add(ui)
    })
    .inner
}

/// Slider filling the row, value shown as a percentage. Returns true when changed.
fn percent_slider(ui: &mut egui::Ui, v: &mut f32) -> bool {
    ui.spacing_mut().slider_width = (ui.available_width() - 44.0).max(60.0);
    let changed = ui.add(egui::Slider::new(v, 0.0..=1.0).show_value(false)).changed();
    ui.label(RichText::new(format!("{:.0}%", *v * 100.0)).size(12.5).color(TEXT));
    changed
}

/// `2 vehicles · 1 weapon`, or `0 models` when the archive has none.
fn models_summary(list: &[rpf2glb::vehicle::VehicleEntry]) -> String {
    let parts: Vec<String> = [AssetKind::Vehicle, AssetKind::Weapon, AssetKind::Ped]
        .into_iter()
        .filter_map(|k| {
            let n = list.iter().filter(|v| v.kind == k).count();
            (n > 0).then(|| format!("{n} {}{}", k.label(), if n == 1 { "" } else { "s" }))
        })
        .collect();
    if parts.is_empty() { "0 models".into() } else { parts.join(" · ") }
}

/// Full-width selectable vehicle row: hover fades in, selection bar grows in.
fn vehicle_row(ui: &mut egui::Ui, name: &str, meta: &str, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let h = anim_t(ui, resp.id.with("h"), resp.hovered(), 0.14);
    let s = anim_t(ui, resp.id.with("s"), selected, 0.22);
    let p = ui.painter();
    let fill = mix(mix(Color32::TRANSPARENT, BG2, h), Color32::from_rgb(38, 32, 60), s);
    if fill.a() > 0 {
        p.rect_filled(rect, 10.0, fill);
    }
    if s > 0.01 {
        let bar_h = (rect.height() - 16.0) * s;
        p.rect_filled(egui::Rect::from_center_size(egui::pos2(rect.left() + 1.5, rect.center().y), egui::vec2(3.0, bar_h)), 2.0, ACCENT);
    }
    let col = mix(Color32::from_rgb(210, 212, 222), Color32::WHITE, s.max(h));
    p.text(egui::pos2(rect.left() + 14.0 + s * 2.0, rect.center().y), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(14.0), col);
    p.text(egui::pos2(rect.right() - 12.0, rect.center().y), egui::Align2::RIGHT_CENTER, meta, egui::FontId::proportional(11.0), mix(DIM, Color32::from_rgb(196, 170, 255), s));
    resp
}

/// Equal-width segmented control with a sliding selection indicator. Labels shaped
/// "<icon> <text>" collapse to icon-only (with a tooltip) when segments are too narrow.
/// Returns true when the selection changed.
/// `175856` -> `175,856`.
fn group_digits(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn segmented(ui: &mut egui::Ui, options: &[&str], selected: &mut usize) -> bool {
    let (rect, bg) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::hover());
    ui.painter().rect(rect, 10.0, BG2, egui::Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
    let w = (rect.width() - 6.0) / options.len() as f32;
    let font = egui::FontId::proportional(13.0);
    let fits = options.iter().all(|l| ui.painter().layout_no_wrap(l.to_string(), font.clone(), TEXT).size().x + 14.0 <= w);
    // Sliding indicator under the labels.
    let pos = anim_v(ui, bg.id.with(("seg_pos", options.len())), *selected as f32, 0.2);
    let ind = egui::Rect::from_min_size(egui::pos2(rect.left() + 3.0 + w * pos, rect.top() + 3.0), egui::vec2(w, rect.height() - 6.0));
    ui.painter().rect(ind, 8.0, BG3, egui::Stroke::new(1.0, Color32::from_rgb(64, 66, 80)), egui::StrokeKind::Inside);
    let mut changed = false;
    for (i, label) in options.iter().enumerate() {
        let seg = egui::Rect::from_min_size(egui::pos2(rect.left() + 3.0 + w * i as f32, rect.top() + 3.0), egui::vec2(w, rect.height() - 6.0));
        let mut r = ui.interact(seg, ui.scope_id().with(("seg", i, *label)), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let closeness = (1.0 - (pos - i as f32).abs()).clamp(0.0, 1.0);
        let h = anim_t(ui, r.id.with("h"), r.hovered() && *selected != i, 0.12);
        if h > 0.01 {
            ui.painter().rect_filled(seg, 8.0, Color32::from_rgb(30, 31, 38).gamma_multiply(h));
        }
        let col = mix(mix(DIM, Color32::from_rgb(220, 222, 232), h), Color32::WHITE, closeness);
        let icon_split = label.char_indices().nth(1).filter(|(_, c)| *c == ' ').map(|(i, _)| (&label[..i], label[i..].trim()));
        let text = match (fits, icon_split) {
            (false, Some((icon, rest))) => {
                r = r.on_hover_text(rest);
                icon.to_string()
            }
            _ => label.to_string(),
        };
        ui.painter().text(seg.center(), egui::Align2::CENTER_CENTER, text, if fits { font.clone() } else { egui::FontId::proportional(14.0) }, col);
        if r.clicked() && *selected != i {
            *selected = i;
            changed = true;
        }
    }
    changed
}

/// Tab title + muted subtitle.
fn tab_header(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    ui.label(RichText::new(title).size(16.0).color(Color32::WHITE));
    ui.label(RichText::new(subtitle).size(12.0).color(DIM));
    ui.add_space(4.0);
}

/// Small, quieter helper text.
fn hint_line(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(11.0).color(Color32::from_rgb(100, 103, 116)));
}

/// Thin gradient progress bar (the accent ramp, like the reference's progress tracks).
fn progress_bar(ui: &mut egui::Ui, frac: f32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), egui::Sense::hover());
    ui.painter().rect_filled(r, 3.0, BG2);
    let w = (r.width() * frac.clamp(0.0, 1.0)).max(6.0);
    paint_gradient_pill(ui.painter(), egui::Rect::from_min_size(r.min, egui::vec2(w, r.height())), &GRADIENT, 255);
}

/// Centered empty state: icon, title, one line of guidance.
fn empty_state(ui: &mut egui::Ui, icon: &str, title: &str, body: &str) {
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(icon).size(28.0).color(Color32::from_rgb(70, 72, 88)));
        ui.add_space(6.0);
        ui.label(RichText::new(title).size(15.0).color(Color32::WHITE));
        ui.label(RichText::new(body).size(12.0).color(DIM));
    });
}

/// macOS-style "sidebar" glyph: a rounded window with the edge pane shaded.
fn paint_sidebar_glyph(p: &egui::Painter, center: egui::Pos2, left: bool, color: Color32) {
    let r = egui::Rect::from_center_size(center, egui::vec2(17.0, 14.0));
    let stroke = egui::Stroke::new(1.4, color);
    p.rect_stroke(r, 3.5, stroke, egui::StrokeKind::Middle);
    let x = if left { r.left() + 6.0 } else { r.right() - 6.0 };
    let pane = if left { egui::Rect::from_x_y_ranges(r.left()..=x, r.y_range()) } else { egui::Rect::from_x_y_ranges(x..=r.right(), r.y_range()) };
    let cr = if left {
        egui::CornerRadius { nw: 3, sw: 3, ne: 0, se: 0 }
    } else {
        egui::CornerRadius { ne: 3, se: 3, nw: 0, sw: 0 }
    };
    p.rect_filled(pane.shrink(0.7), cr, color.gamma_multiply(0.35));
    p.vline(x, r.y_range(), stroke);
}

/// 30×30 icon button showing the sidebar glyph (hover fades in).
fn sidebar_toggle(ui: &mut egui::Ui, left: bool, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::click());
    let resp = resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand);
    let h = anim_t(ui, resp.id.with("h"), resp.hovered(), 0.12);
    if h > 0.01 {
        ui.painter().rect_filled(rect, 9.0, BG2.gamma_multiply(h));
    }
    paint_sidebar_glyph(ui.painter(), rect.center(), left, mix(DIM, Color32::WHITE, h));
    resp
}

/// Collapsed panel rail: card with the expand toggle and quick icons.
/// Returns `Some(None)` for the toggle, `Some(Some(i))` for item `i`.
fn rail(ui: &mut egui::Ui, left: bool, tip: &str, items: &[(&str, &str)]) -> Option<Option<usize>> {
    let mut hit = None;
    card().corner_radius(18).inner_margin(egui::Margin::symmetric(8, 12)).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        ui.vertical_centered(|ui| {
            if sidebar_toggle(ui, left, tip).clicked() {
                hit = Some(None);
            }
            ui.add_space(6.0);
            let (r, _) = ui.allocate_exact_size(egui::vec2(24.0, 1.0), egui::Sense::hover());
            ui.painter().rect_filled(r, 0.0, LINE);
            ui.add_space(6.0);
            for (i, (icon, label)) in items.iter().enumerate() {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::click());
                let resp = resp.on_hover_text(*label).on_hover_cursor(egui::CursorIcon::PointingHand);
                let h = anim_t(ui, resp.id.with("h"), resp.hovered(), 0.12);
                if h > 0.01 {
                    ui.painter().rect_filled(rect, 10.0, BG2.gamma_multiply(h));
                }
                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, *icon, egui::FontId::proportional(14.0 + h), mix(DIM, Color32::WHITE, h));
                if resp.clicked() {
                    hit = Some(Some(i));
                }
                ui.add_space(2.0);
            }
        });
    });
    hit
}

/// Small rounded text chip button.
fn chip(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).size(12.0).color(TEXT)).corner_radius(8).min_size(egui::vec2(0.0, 24.0)))
}

/// Frameless text action (header navigation): light text, subtle rounded hover.
fn nav_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(14.0), TEXT);
    let size = egui::vec2(galley.size().x + 20.0, 30.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.painter().rect_filled(rect, 9.0, BG2);
    }
    let color = if hovered { Color32::WHITE } else { Color32::from_rgb(200, 202, 212) };
    let g = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(14.0), color);
    ui.painter().galley(rect.center() - g.size() * 0.5, g, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Secondary pill: dark fill, hairline border; fades to a lighter fill on hover.
fn pill_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(13.5), TEXT);
    let size = egui::vec2(galley.size().x + 28.0, 30.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { egui::Sense::click() } else { egui::Sense::hover() });
    let h = if enabled { anim_t(ui, resp.id.with("h"), resp.hovered(), 0.14) } else { 0.0 };
    let d = if enabled { anim_t(ui, resp.id.with("d"), resp.is_pointer_button_down_on(), 0.08) } else { 0.0 };
    let r = rect.shrink(d * 0.8);
    ui.painter().rect(r, 15.0, mix(BG2, BG3, h), egui::Stroke::new(1.0, mix(LINE, Color32::from_rgb(70, 72, 88), h)), egui::StrokeKind::Inside);
    let color = if enabled { mix(Color32::from_rgb(212, 214, 224), Color32::WHITE, h) } else { DIM };
    let g = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(13.5), color);
    ui.painter().galley(r.center() - g.size() * 0.5, g, color);
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// Paint the four areas between `rect`'s square corners and a rounded outline in `color`,
/// so content drawn edge-to-edge (the 3D view) appears to have rounded corners.
fn paint_corner_masks(painter: &egui::Painter, rect: egui::Rect, r: f32, color: Color32) {
    let corners = [
        (rect.left_top(), egui::pos2(rect.left() + r, rect.top() + r), 180.0f32),
        (rect.right_top(), egui::pos2(rect.right() - r, rect.top() + r), 270.0),
        (rect.right_bottom(), egui::pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (rect.left_bottom(), egui::pos2(rect.left() + r, rect.bottom() - r), 90.0),
    ];
    for (corner, center, start) in corners {
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(corner, color);
        let n = 12;
        for k in 0..=n {
            let a = (start + 90.0 * k as f32 / n as f32).to_radians();
            mesh.colored_vertex(center + egui::vec2(a.cos(), a.sin()) * r, color);
            if k > 0 {
                mesh.add_triangle(0, k as u32, k as u32 + 1);
            }
        }
        painter.add(egui::Shape::mesh(mesh));
    }
}

/// Dashed outline of a rounded rectangle (drop zones).
pub fn dashed_rounded_rect(painter: &egui::Painter, rect: egui::Rect, radius: f32, stroke: egui::Stroke) {
    let r = radius.min(rect.width() * 0.5).min(rect.height() * 0.5);
    let mut pts = Vec::new();
    let corners = [
        (egui::pos2(rect.right() - r, rect.top() + r), -90.0f32),
        (egui::pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (egui::pos2(rect.left() + r, rect.bottom() - r), 90.0),
        (egui::pos2(rect.left() + r, rect.top() + r), 180.0),
    ];
    pts.push(egui::pos2(rect.left() + r, rect.top()));
    for (c, start) in corners {
        for k in 0..=8 {
            let a = (start + k as f32 * 90.0 / 8.0).to_radians();
            pts.push(c + egui::vec2(a.cos(), a.sin()) * r);
        }
    }
    pts.push(egui::pos2(rect.left() + r, rect.top()));
    painter.extend(egui::Shape::dashed_line(&pts, stroke, 10.0, 7.0));
}

/// Rotating gradient arc (logo colours) used as a loading spinner.
fn paint_spinner(p: &egui::Painter, c: egui::Pos2, r: f32, time: f32, alpha: f32) {
    p.circle_stroke(c, r, egui::Stroke::new(r * 0.16, Color32::from_white_alpha((14.0 * alpha) as u8)));
    let n = 40;
    let start = time * 5.0;
    let sweep = std::f32::consts::PI * (1.2 + 0.5 * (time * 2.2).sin());
    for i in 0..n {
        let a0 = start + sweep * i as f32 / n as f32;
        let a1 = start + sweep * (i + 1) as f32 / n as f32;
        let pt = |a: f32| c + egui::vec2(a.cos(), a.sin()) * r;
        let col = lerp_color(&GRADIENT, i as f32 / n as f32).gamma_multiply(alpha * (0.35 + 0.65 * i as f32 / n as f32));
        p.line_segment([pt(a0), pt(a1)], egui::Stroke::new(r * 0.16, col));
    }
}

/// Small gradient ring used as the app mark.
fn paint_logo_ring(painter: &egui::Painter, center: egui::Pos2, radius: f32) {
    let n = 48;
    for i in 0..n {
        let a0 = i as f32 / n as f32 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let a1 = (i + 1) as f32 / n as f32 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let p = |a: f32| center + egui::vec2(a.cos(), a.sin()) * radius;
        painter.line_segment([p(a0), p(a1)], egui::Stroke::new(3.2, lerp_color(&GRADIENT, i as f32 / n as f32)));
    }
}

/// Tinted pill tag (like status chips): coloured text on a faint tint of the same colour.
fn tag(ui: &mut egui::Ui, text: &str, color: Color32, on: bool) -> egui::Response {
    let (fg, bg) = if on { (color, color.gamma_multiply(0.14)) } else { (Color32::from_rgb(70, 72, 82), Color32::TRANSPARENT) };
    egui::Frame::NONE
        .fill(bg)
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(6, 1))
        .show(ui, |ui| ui.label(RichText::new(text).size(10.5).strong().color(fg)))
        .response
}

fn card() -> egui::Frame {
    egui::Frame::NONE.fill(BG1).corner_radius(14).inner_margin(egui::Margin::same(10)).stroke(egui::Stroke::new(1.0, LINE))
}

#[derive(Default)]
struct TreeNode {
    children: BTreeMap<String, TreeNode>,
    file: Option<(usize, u64, bool)>,
}

impl TreeNode {
    fn build(s: &ArchiveSummary) -> Self {
        let mut root = TreeNode::default();
        for (i, f) in s.files.iter().enumerate() {
            let mut cur = &mut root;
            for part in f.path.split('/') {
                cur = cur.children.entry(part.to_string()).or_default();
            }
            cur.file = Some((i, f.size, f.is_resource));
        }
        root
    }
}

enum TexAction {
    Replace,
    Save,
    Reset,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum InspectorTab {
    Textures,
    Materials,
    Stats,
    Log,
}

pub struct App {
    worker: Worker,
    archive: Option<ArchiveSummary>,
    tree: Option<TreeNode>,
    selected: Option<usize>,
    scene: Option<Arc<Scene>>,
    scene_vehicle: Option<usize>,
    groups: Vec<(String, PartCategory, bool)>,
    load_opts: LoadOptions,
    export_opts: ExportOptions,
    /// Main Export button mode: optimized web .glb instead of the lossless one.
    export_web: bool,
    /// Settings for optimized (web / three.js) exports.
    web_opts: WebOptions,
    viewport: Viewport3d,
    thumbs: Vec<Option<egui::TextureHandle>>,
    logs: Vec<(Level, String)>,
    busy: Option<String>,
    batch: Option<(usize, usize)>,
    keys: String,
    filter: String,
    tab: InspectorTab,
    pending_reframe: bool,
    paint: [Paint; 2],
    paint_set: Option<usize>,
    /// Fitted tuning parts: slot (`VMT_*`) -> part model name.
    tuning: BTreeMap<String, String>,
    /// Remembered tunes + presets (persisted).
    tunes: TuneStore,
    /// Tune to apply (paint) once the vehicle being loaded arrives.
    pending_tune: Option<Tune>,
    preset_name: String,
    last_tune_save: std::time::Instant,
    /// The scene exactly as loaded (before texture replacements).
    pristine: Option<Arc<Scene>>,
    /// Texture replacements for the current car: texture name (lower case) -> image path.
    tex_overrides: BTreeMap<String, std::path::PathBuf>,
    /// Decoded replacement images, keyed by path.
    image_cache: std::collections::HashMap<std::path::PathBuf, Arc<(u32, u32, Arc<Vec<u8>>)>>,
    /// Texture card rectangles from the last frame (drop targets).
    tex_cards: Vec<(String, egui::Rect)>,
    /// Name of the texture shown in the viewer popup.
    tex_view: Option<String>,
    /// Its GPU upload, keyed by the pixel buffer's address so a Replace/Reset re-uploads.
    tex_view_handle: Option<(usize, egui::TextureHandle)>,
    /// Viewer zoom (1 = fit) and pan offset in screen points.
    tex_view_zoom: f32,
    tex_view_pan: egui::Vec2,
    dragging_image: bool,
    /// Shaders tab: show only shaders with missing textures.
    shaders_missing_only: bool,
    /// Log tab level filter: 0 all, 1 warnings+errors, 2 errors.
    log_filter: usize,
    /// Part groups hovered this frame (Parts list) and part indices (Stats list).
    hover_groups: Vec<String>,
    hover_parts: Vec<usize>,
    /// Part group being revealed in the Parts list: (group, start time, scroll pending).
    locate: Option<(String, f64, bool)>,
    /// Transient notifications: (level, text, created at).
    toasts: Vec<(Level, String, Option<f64>)>,
    /// Loose add-ons fitted to the current car (custom wheel, texture packs).
    extras: Extras,
    /// Loose .ydr / .ytd files discovered next to the open archive.
    loose: Vec<std::path::PathBuf>,
    archive_dir: Option<std::path::PathBuf>,
}

fn style(ctx: &egui::Context) {
    use egui::{CornerRadius, FontId, Stroke, TextStyle};
    let mut v = egui::Visuals::dark();
    let r = CornerRadius::same(12);
    v.panel_fill = BG1;
    v.window_fill = BG1;
    v.window_stroke = Stroke::new(1.0, LINE);
    v.window_corner_radius = CornerRadius::same(16);
    v.menu_corner_radius = CornerRadius::same(14);
    v.extreme_bg_color = BG0;
    v.faint_bg_color = Color32::from_rgb(20, 21, 26);
    v.code_bg_color = BG2;
    v.text_edit_bg_color = Some(BG2);
    v.override_text_color = Some(TEXT);
    v.hyperlink_color = ACCENT;
    v.warn_fg_color = WARN;
    v.error_fg_color = ERR;
    v.selection.bg_fill = Color32::from_rgb(56, 40, 96);
    v.selection.stroke = Stroke::new(1.0, Color32::from_rgb(196, 170, 255));
    v.slider_trailing_fill = true;
    v.striped = false;
    v.indent_has_left_vline = false;
    v.window_shadow = egui::Shadow { offset: [0, 10], blur: 30, spread: 0, color: Color32::from_black_alpha(140) };
    v.popup_shadow = egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(140) };

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = BG1;
    w.noninteractive.weak_bg_fill = BG1;
    w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    w.noninteractive.corner_radius = r;
    w.inactive.bg_fill = BG2;
    w.inactive.weak_bg_fill = BG2;
    w.inactive.bg_stroke = Stroke::new(1.0, LINE);
    w.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    w.inactive.corner_radius = r;
    w.hovered.bg_fill = BG3;
    w.hovered.weak_bg_fill = BG3;
    w.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(64, 66, 80));
    w.hovered.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    w.hovered.corner_radius = r;
    w.hovered.expansion = 0.0;
    w.active.bg_fill = Color32::from_rgb(46, 47, 58);
    w.active.weak_bg_fill = Color32::from_rgb(46, 47, 58);
    w.active.bg_stroke = Stroke::new(1.0, Color32::from_rgb(80, 82, 98));
    w.active.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    w.active.corner_radius = r;
    w.open.bg_fill = BG3;
    w.open.weak_bg_fill = BG3;
    w.open.bg_stroke = Stroke::new(1.0, Color32::from_rgb(64, 66, 80));
    w.open.corner_radius = r;

    ic::install(ctx);
    // Always dark, regardless of the OS theme.
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, v);
    ctx.style_mut_of(egui::Theme::Dark, |s| {
        s.spacing.item_spacing = egui::vec2(8.0, 7.0);
        s.spacing.button_padding = egui::vec2(12.0, 6.0);
        s.spacing.interact_size.y = 26.0;
        s.spacing.indent = 16.0;
        s.spacing.menu_margin = egui::Margin::same(10);
        s.spacing.window_margin = egui::Margin::same(12);
        s.spacing.slider_rail_height = 6.0;
        // Quiet scrollbars: thin, floating, invisible until you scroll or hover the edge,
        // with a small gutter so they never sit on top of controls.
        let mut sc = egui::style::ScrollStyle::floating();
        sc.bar_width = 6.0;
        sc.floating_width = 3.0;
        sc.floating_allocated_width = 10.0;
        sc.bar_inner_margin = 2.0;
        sc.bar_outer_margin = 0.0;
        sc.handle_min_length = 24.0;
        sc.dormant_background_opacity = 0.0;
        sc.active_background_opacity = 0.0;
        sc.interact_background_opacity = 0.12;
        sc.dormant_handle_opacity = 0.0;
        sc.active_handle_opacity = 0.35;
        sc.interact_handle_opacity = 0.6;
        s.spacing.scroll = sc;
        s.text_styles.insert(TextStyle::Body, FontId::proportional(14.0));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(14.0));
        s.text_styles.insert(TextStyle::Heading, FontId::proportional(21.0));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(11.5));
        s.text_styles.insert(TextStyle::Monospace, FontId::monospace(12.0));
    });
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        style(&cc.egui_ctx);
        Self {
            worker: Worker::spawn(cc.egui_ctx.clone()),
            archive: None,
            tree: None,
            selected: None,
            scene: None,
            scene_vehicle: None,
            groups: Vec::new(),
            load_opts: LoadOptions::default(),
            export_opts: ExportOptions::default(),
            export_web: false,
            web_opts: WebOptions::WEB,
            viewport: Viewport3d::default(),
            thumbs: Vec::new(),
            logs: vec![(Level::Info, "Ready. Open a dlc.rpf or a .glb model to begin.".into())],
            busy: None,
            batch: None,
            keys: "no keys (OPEN / unencrypted archives)".into(),
            filter: String::new(),
            tab: InspectorTab::Textures,
            pending_reframe: true,
            paint: [Paint::SILVER; 2],
            paint_set: None,
            tuning: BTreeMap::new(),
            tunes: TuneStore::load(),
            pending_tune: None,
            preset_name: String::new(),
            last_tune_save: std::time::Instant::now(),
            pristine: None,
            tex_overrides: BTreeMap::new(),
            image_cache: std::collections::HashMap::new(),
            tex_cards: Vec::new(),
            tex_view: None,
            tex_view_handle: None,
            tex_view_zoom: 1.0,
            tex_view_pan: egui::Vec2::ZERO,
            dragging_image: false,
            shaders_missing_only: false,
            log_filter: 0,
            hover_groups: Vec::new(),
            hover_parts: Vec::new(),
            locate: None,
            toasts: Vec::new(),
            extras: Extras::default(),
            loose: Vec::new(),
            archive_dir: None,
        }
        .with_startup_file()
        .with_saved_view()
    }

    /// Apply saved viewer/loading preferences.
    fn with_saved_view(mut self) -> Self {
        let v = self.tunes.ui.view;
        self.viewport.settings = v.render;
        self.load_opts.lod = [Lod::High, Lod::Medium, Lod::Low][(v.lod as usize).min(2)];
        self.load_opts.prefer_hi_model = v.prefer_hi_model;
        self.load_opts.instance_wheels = v.instance_wheels;
        self.load_opts.flip_v = v.flip_v;
        self.load_opts.optimize_wheels = v.optimize_wheels;
        self.export_opts.vertex_colors = v.vertex_colors;
        self.export_web = v.export_web;
        self.web_opts = v.web;
        self.tab = [InspectorTab::Textures, InspectorTab::Materials, InspectorTab::Stats, InspectorTab::Log][(v.tab as usize).min(3)];
        self
    }

    /// `RPF2GLB path/to/dlc.rpf` (or `model.glb`) opens it on launch.
    fn with_startup_file(mut self) -> Self {
        if let Some(p) = std::env::args_os().nth(1).map(std::path::PathBuf::from).filter(|p| p.is_file()) {
            self.open_path(p);
        }
        self
    }

    fn poll(&mut self) {
        while let Ok(ev) = self.worker.rx.try_recv() {
            match ev {
                Event::Log(l, m) => {
                    let toast = if m.starts_with("exported ") {
                        Some(format!("Exported {}", m.trim_start_matches("exported ").split(" (").next().and_then(|p| std::path::Path::new(p).file_name()).map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()))
                    } else if m.starts_with("batch export finished") {
                        Some(m.replacen("batch export finished: ", "Batch export done · ", 1))
                    } else if m.starts_with("loaded GTA V keys") {
                        Some("Keys loaded".to_string())
                    } else {
                        None
                    };
                    if let Some(t) = toast {
                        self.toasts.push((l, t, None));
                    }
                    if l == Level::Error && m.starts_with("could not open") {
                        self.toasts.push((Level::Error, "Could not open file · see Log".into(), None));
                    }
                    if l == Level::Error && m.starts_with("export failed") {
                        self.toasts.push((Level::Error, "Export failed · see Log".into(), None));
                    }
                    self.logs.push((l, m));
                }
                Event::Busy(b) => {
                    self.busy = b;
                    if self.busy.is_none() {
                        self.batch = None;
                    }
                }
                Event::KeysLoaded(d) => self.keys = d,
                Event::ArchiveOpened(s) => {
                    self.archive_dir = s.path.parent().map(|p| p.to_path_buf());
                    self.loose = self.archive_dir.as_deref().map(discover_addons).unwrap_or_default();
                    if !self.loose.is_empty() {
                        self.logs.push((Level::Info, format!("found {} loose add-on file(s) next to the archive", self.loose.len())));
                    }
                    self.tree = Some(TreeNode::build(&s));
                    self.selected = None;
                    self.scene = None;
                    self.scene_vehicle = None;
                    self.groups.clear();
                    self.thumbs.clear();
                    self.viewport.set_scene(None, true);
                    let first = (!s.vehicles.is_empty()).then_some(0);
                    self.archive = Some(s);
                    if let Some(i) = first {
                        self.select_vehicle(i);
                    }
                }
                Event::VehicleLoaded { index, scene } => {
                    let reframe = self.pending_reframe || self.scene_vehicle != Some(index);
                    // Keep part visibility across LOD switches where groups match.
                    let old: BTreeMap<String, bool> = self.groups.iter().map(|(g, _, v)| (g.clone(), *v)).collect();
                    self.groups = scene.groups().into_iter().map(|(g, c)| {
                        let v = old.get(&g).copied().unwrap_or(true);
                        (g, c, v)
                    }).collect();
                    self.thumbs = vec![None; scene.textures.len()];
                    if let Some(t) = self.pending_tune.take() {
                        // Restoring a remembered tune or applying a preset.
                        apply_tune_paint(&t, &scene, &mut self.paint, &mut self.paint_set);
                        self.tuning.retain(|_, m| scene.mods.iter().any(|p| &p.model == m));
                    } else if self.scene_vehicle != Some(index) || self.paint_set.is_some() {
                        // New vehicle (or a factory set was active): take the scene's paint.
                        self.paint = scene.paint;
                        // `then`, not `then_some`: the argument must not be evaluated when there are
                        // no paint sets (weapons, peds), or `len() - 1` underflows.
                        self.paint_set = (!scene.paint_sets.is_empty()).then(|| self.paint_set.unwrap_or(0).min(scene.paint_sets.len() - 1));
                        if let Some(i) = self.paint_set {
                            let (a, b) = paint_for_set(&scene, i);
                            self.paint = [a, b];
                        }
                    }
                    self.scene_vehicle = Some(index);
                    self.viewport.set_scene(Some(scene.clone()), reframe);
                    self.pristine = Some(scene.clone());
                    self.scene = Some(scene);
                    self.pending_reframe = false;
                    if !self.tex_overrides.is_empty() {
                        self.apply_texture_overrides();
                    }
                }
                Event::ModelLoaded(scene) => {
                    // A standalone model: no archive vehicle, tuning or tune memory applies.
                    self.selected = None;
                    self.scene_vehicle = None;
                    self.pending_tune = None;
                    self.tuning.clear();
                    self.tex_overrides.clear();
                    self.extras = Extras::default();
                    self.paint_set = None;
                    self.paint = scene.paint;
                    self.groups = scene.groups().into_iter().map(|(g, c)| (g, c, true)).collect();
                    self.thumbs = vec![None; scene.textures.len()];
                    self.viewport.set_scene(Some(scene.clone()), true);
                    self.pristine = Some(scene.clone());
                    self.toasts.push((Level::Ok, format!("Opened {}", scene.name), None));
                    self.scene = Some(scene);
                    self.pending_reframe = false;
                }
                Event::BatchProgress { done, total } => self.batch = Some((done, total)),
            }
        }
        if self.logs.len() > 5000 {
            self.logs.drain(..self.logs.len() - 5000);
        }
    }

    /// Open `.rpf` files dropped onto the window; draw a drop overlay while hovering.
    fn handle_drops(&mut self, ctx: &egui::Context) {
        let (hovered, dropped) = ctx.input(|i| (i.raw.hovered_files.clone(), i.raw.dropped_files.clone()));
        let is_image = |p: &std::path::Path| p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "tga" | "bmp"));
        self.dragging_image = hovered.iter().any(|f| f.path.as_deref().is_some_and(is_image));
        if self.dragging_image {
            // Images are dropped onto a texture card; no full-window overlay.
            self.tab = InspectorTab::Textures;
        } else if !hovered.is_empty() {
            let ext_ok = |p: &std::path::Path| p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "rpf" | "ydr" | "ytd" | "glb" | "gltf"));
            let ok = hovered.iter().any(|f| f.path.as_deref().is_none_or(ext_ok));
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop_overlay")));
            let screen = ctx.content_rect();
            painter.rect_filled(screen, 0.0, Color32::from_black_alpha(170));
            let zone = screen.shrink(40.0);
            let color = if ok { ACCENT } else { ERR };
            painter.rect_filled(zone, 24.0, color.gamma_multiply(0.06));
            dashed_rounded_rect(&painter, zone, 24.0, egui::Stroke::new(2.0, color));
            painter.text(zone.center() - egui::vec2(0.0, 26.0), egui::Align2::CENTER_CENTER, ic::CLOUD_UP, egui::FontId::proportional(56.0), color);
            let kind = hovered.iter().find_map(|f| f.path.as_ref()).and_then(|p| p.extension()).map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            let msg = match (ok, kind.as_str()) {
                (true, "ydr") => "Drop to fit these wheels",
                (true, "glb" | "gltf") => "Drop to view this model",
                (true, "ytd") => "Drop to apply this vinyl / texture pack",
                (true, _) => "Drop to open the archive",
                (false, _) => "Drop a .rpf, .glb, .ydr or .ytd file",
            };
            painter.text(zone.center() + egui::vec2(0.0, 34.0), egui::Align2::CENTER_CENTER, msg, egui::FontId::proportional(20.0), Color32::WHITE);
        }
        if let Some(f) = dropped.iter().map(|f| f.path().to_path_buf()).find(|p| !p.as_os_str().is_empty()) {
            if is_image(&f) {
                let pos = ctx.input(|i| i.pointer.latest_pos());
                let target = pos.and_then(|p| self.tex_cards.iter().find(|(_, r)| r.contains(p)).map(|(n, _)| n.clone()));
                match target {
                    Some(name) => self.replace_texture_from(&name, f),
                    None => self.logs.push((Level::Warn, "drop the image onto a texture card in the Textures tab to replace it".into())),
                }
            } else if f.extension().is_some_and(|e| e.eq_ignore_ascii_case("ydr")) && self.scene.is_some() {
                self.extras.wheel = Some(f.clone());
                self.toasts.push((Level::Ok, format!("Fitting wheels · {}", addon_label(&f, None)), None));
                self.reload();
            } else if f.extension().is_some_and(|e| e.eq_ignore_ascii_case("ytd")) && self.scene.is_some() {
                self.extras.texture_packs = vec![f.clone()];
                self.toasts.push((Level::Ok, "Applying vinyl / texture pack".to_string(), None));
                self.reload();
            } else if is_model(&f) || f.extension().is_some_and(|e| e.eq_ignore_ascii_case("rpf")) {
                self.open_path(f);
            } else {
                self.logs.push((Level::Warn, format!("not an .rpf archive or .glb model: {}", f.display())));
            }
        }
    }

    fn open_archive_dialog(&mut self) {
        if let Some(p) = rfd::FileDialog::new()
            .add_filter("Archive or model", &["rpf", "glb", "gltf"])
            .add_filter("RPF archive", &["rpf"])
            .add_filter("glTF model", &["glb", "gltf"])
            .add_filter("All files", &["*"])
            .pick_file()
        {
            self.open_path(p);
        }
    }

    /// Open an `.rpf` archive, or a `.glb` / `.gltf` model for viewing.
    fn open_path(&mut self, p: std::path::PathBuf) {
        if is_model(&p) {
            // Clear the selection so the viewport shows the full loader while it parses.
            self.selected = None;
            self.worker.send(Command::OpenModel(p));
        } else {
            self.worker.send(Command::OpenArchive(p));
        }
    }

    fn select_vehicle(&mut self, i: usize) {
        self.selected = Some(i);
        self.pending_reframe = true;
        let name = self.archive.as_ref().and_then(|a| a.vehicles.get(i)).map(|v| v.name.clone()).unwrap_or_default();
        // Restore this car's last setup, if any.
        let saved = self.tunes.current(&name).cloned();
        self.tuning = saved.as_ref().map(|t| t.parts.clone()).unwrap_or_default();
        self.tex_overrides = saved.as_ref().map(|t| t.textures.iter().map(|(k, v)| (k.clone(), v.into())).collect()).unwrap_or_default();
        self.extras = saved.as_ref().map(tune_extras).unwrap_or_default();
        self.pending_tune = saved;
        let mods = self.tuning.values().cloned().collect();
        self.worker.send(Command::LoadVehicle { index: i, opts: self.load_opts, mods, extras: self.extras.clone() });
    }

    /// Apply a preset (or the Stock setup) to the current vehicle.
    fn apply_tune(&mut self, t: Tune) {
        let Some(scene) = self.scene.clone() else { return };
        let tex: BTreeMap<String, std::path::PathBuf> = t.textures.iter().map(|(k, v)| (k.clone(), v.into())).collect();
        if tex != self.tex_overrides {
            self.tex_overrides = tex;
            self.apply_texture_overrides();
        }
        let extras = tune_extras(&t);
        if t.parts == self.tuning && extras == self.extras {
            apply_tune_paint(&t, &scene, &mut self.paint, &mut self.paint_set);
        } else {
            self.extras = extras;
            self.tuning = t.parts.clone();
            self.pending_tune = Some(t);
            self.reload();
        }
    }

    fn current_tune(&self) -> Tune {
        Tune {
            parts: self.tuning.clone(),
            paint_set: self.paint_set,
            paint: if self.paint_set.is_none() { Some([self.paint[0].into(), self.paint[1].into()]) } else { None },
            textures: self.tex_overrides.iter().map(|(k, v)| (k.clone(), v.to_string_lossy().into_owned())).collect(),
            wheel: self.extras.wheel.as_ref().map(|p| p.to_string_lossy().into_owned()),
            texture_packs: self.extras.texture_packs.iter().map(|p| p.to_string_lossy().into_owned()).collect(),
        }
    }

    /// Rebuild the displayed scene from the pristine one with all texture replacements applied.
    fn apply_texture_overrides(&mut self) {
        let Some(base) = self.pristine.clone() else { return };
        let mut scene = (*base).clone();
        let mut failed = Vec::new();
        for (name, path) in self.tex_overrides.clone() {
            match self.load_image(&path) {
                Ok(img) => {
                    let label = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    if !scene.replace_texture(&name, img.0, img.1, img.2.clone(), &label) {
                        failed.push(name.clone());
                        self.logs.push((Level::Warn, format!("texture {name} is not in this car; replacement skipped")));
                    }
                }
                Err(e) => {
                    failed.push(name.clone());
                    self.logs.push((Level::Error, format!("could not load {}: {e}", path.display())));
                }
            }
        }
        for f in failed {
            self.tex_overrides.remove(&f);
        }
        let scene = Arc::new(scene);
        self.thumbs = vec![None; scene.textures.len()];
        self.viewport.set_scene(Some(scene.clone()), false);
        self.scene = Some(scene);
    }

    fn load_image(&mut self, path: &std::path::Path) -> Result<Arc<(u32, u32, Arc<Vec<u8>>)>, String> {
        if let Some(i) = self.image_cache.get(path) {
            return Ok(i.clone());
        }
        let img = image::open(path).map_err(|e| e.to_string())?.to_rgba8();
        let (w, h) = img.dimensions();
        if w == 0 || h == 0 || w > 8192 || h > 8192 {
            return Err(format!("unsupported image size {w}×{h} (max 8192)"));
        }
        let entry = Arc::new((w, h, Arc::new(img.into_raw())));
        self.image_cache.insert(path.to_path_buf(), entry.clone());
        Ok(entry)
    }

    fn replace_texture_from(&mut self, name: &str, path: std::path::PathBuf) {
        self.image_cache.remove(&path); // pick up edits to the same file
        self.tex_overrides.insert(name.to_ascii_lowercase(), path.clone());
        self.apply_texture_overrides();
        if self.tex_overrides.contains_key(&name.to_ascii_lowercase()) {
            self.logs.push((Level::Ok, format!("replaced texture {name} with {}", path.display())));
            self.toasts.push((Level::Ok, format!("Replaced {name}"), None));
        }
    }

    fn current_export_opts(&self, web: bool) -> ExportOptions {
        ExportOptions { web: web.then_some(self.web_opts), ..self.export_opts }
    }

    /// Ask for a path and export the previewed (painted) vehicle, lossless or optimized.
    fn export_current(&mut self, web: bool) {
        let Some(scene) = self.scene.clone() else { return };
        let suggested = if web { format!("{}.web.glb", scene.name) } else { format!("{}.glb", scene.name) };
        let Some(path) = rfd::FileDialog::new().add_filter("glTF binary", &["glb"]).set_file_name(suggested).save_file() else { return };
        let visible = self.part_visibility();
        let mut painted = (*scene).clone();
        painted.apply_paint(self.paint[0], self.paint[1]);
        let opts = self.current_export_opts(web);
        self.worker.send(Command::Export { path, scene: Arc::new(painted), visible, opts });
    }

    /// Dropdown under the Export chevron. Returns `Some(web)` when an export was picked.
    fn export_menu(&mut self, anchor: &egui::Response) -> Option<bool> {
        let mut picked = None;
        let menu_item = |ui: &mut egui::Ui, title: &str, sub: &str, active: bool| -> bool {
            let w = ui.available_width();
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 44.0), egui::Sense::click());
            let h = anim_t(ui, resp.id.with("h"), resp.hovered(), 0.12);
            ui.painter().rect_filled(rect, 10.0, mix(if active { BG2 } else { BG1 }, BG3, h));
            if active {
                ui.painter().rect_filled(egui::Rect::from_min_size(rect.left_top() + egui::vec2(0.0, 10.0), egui::vec2(3.0, 24.0)), 2.0, MAGENTA);
            }
            ui.painter().text(rect.left_top() + egui::vec2(12.0, 7.0), egui::Align2::LEFT_TOP, title, egui::FontId::proportional(13.5), Color32::WHITE);
            ui.painter().text(rect.left_top() + egui::vec2(12.0, 25.0), egui::Align2::LEFT_TOP, sub, egui::FontId::proportional(11.5), DIM);
            resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
        };
        let web_opts = &mut self.web_opts;
        let export_web = &mut self.export_web;
        egui::Popup::from_toggle_button_response(anchor)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .align(egui::RectAlign::BOTTOM_END)
            .gap(8.0)
            .width(330.0)
            .frame(egui::Frame::NONE.fill(BG1).stroke(egui::Stroke::new(1.0, LINE)).corner_radius(14).inner_margin(egui::Margin::same(10)))
            .show(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                if menu_item(ui, &format!("{}  Export .glb", ic::FILE_EXPORT), "Lossless · float geometry · PNG textures", !*export_web) {
                    *export_web = false;
                    picked = Some(false);
                }
                let presets = [
                    ("Export optimized .glb  ·  Web", "three.js / web games · near-identical look", WebOptions::WEB),
                    ("Export optimized .glb  ·  Lite", "mobile / many cars · 1K textures, lighter mesh", WebOptions::LITE),
                ];
                for (title, sub, preset) in presets {
                    if menu_item(ui, &format!("{}  {title}", ic::WAND), sub, *export_web && *web_opts == preset) {
                        *web_opts = preset;
                        *export_web = true;
                        picked = Some(true);
                    }
                }
                let custom = *export_web && !presets.iter().any(|p| p.2 == *web_opts);
                if menu_item(ui, &format!("{}  Export optimized .glb  ·  Custom", ic::SLIDERS), "uses the settings below", custom) {
                    *export_web = true;
                    picked = Some(true);
                }

                ui.add_space(4.0);
                ui.separator();
                if disclosure(ui, "web_opt_settings", &format!("{}  Optimization settings", ic::GEAR)) {
                    let o = web_opts;
                    field_row(ui, "Mesh detail", |ui| {
                        egui::ComboBox::from_id_salt("web_detail").selected_text(o.detail.label()).width(ui.available_width()).show_ui(ui, |ui| {
                            for d in Detail::ALL {
                                ui.selectable_value(&mut o.detail, d, d.label()).on_hover_text(d.hint());
                            }
                        })
                    });
                    ui.label(RichText::new(o.detail.hint()).size(11.0).color(DIM));
                    field_row(ui, "Max texture", |ui| {
                        let name = |s: u32| if s == 0 { "Original".to_string() } else { format!("{s} px") };
                        egui::ComboBox::from_id_salt("web_tex").selected_text(name(o.max_texture)).width(ui.available_width()).show_ui(ui, |ui| {
                            for s in [0, 4096, 2048, 1024, 512] {
                                ui.selectable_value(&mut o.max_texture, s, name(s));
                            }
                        })
                    });
                    field_row(ui, "Format", |ui| {
                        egui::ComboBox::from_id_salt("web_fmt").selected_text(o.tex_format.label()).width(ui.available_width()).show_ui(ui, |ui| {
                            for f in TexFormat::ALL {
                                ui.selectable_value(&mut o.tex_format, f, f.label());
                            }
                        })
                    });
                    if o.tex_format != TexFormat::Png {
                        field_row(ui, "Quality", |ui| ui.add(egui::Slider::new(&mut o.tex_quality, 50..=100)));
                    }
                    ui.checkbox(&mut o.quantize, RichText::new("Quantize (16-bit positions, 8-bit normals)").size(13.0))
                        .on_hover_text("KHR_mesh_quantization: about half the vertex memory, sub-millimetre precision per part.");
                    ui.checkbox(&mut o.meshopt, RichText::new("Meshopt compression").size(13.0))
                        .on_hover_text("EXT_meshopt_compression. In three.js:\nloader.setMeshoptDecoder(MeshoptDecoder)\n(from three/examples/jsm/libs/meshopt_decoder.module.js)");
                    ui.checkbox(&mut o.animations, RichText::new("Animation-ready (pivots + clips)").size(13.0)).on_hover_text(
                        "Doors, bonnet, boot and wheels get hinge pivots, so rotating their node in three.js swings them correctly.\nAdds clips for AnimationMixer: WheelsSpin, DoorsOpen, HoodOpen, TrunkOpen.",
                    );
                }
            });
        picked
    }

    /// Record the visible setup as this car's remembered tune and flush to disk (debounced).
    fn remember_tune(&mut self) {
        // Viewer/loading preferences are saved too, so nothing resets on relaunch.
        let mut prefs = self.tunes.ui;
        prefs.view = crate::tunes::ViewPrefs {
            render: self.viewport.settings,
            lod: match self.load_opts.lod {
                Lod::High | Lod::VeryLow => 0,
                Lod::Medium => 1,
                Lod::Low => 2,
            },
            prefer_hi_model: self.load_opts.prefer_hi_model,
            instance_wheels: self.load_opts.instance_wheels,
            flip_v: self.load_opts.flip_v,
            optimize_wheels: self.load_opts.optimize_wheels,
            vertex_colors: self.export_opts.vertex_colors,
            export_web: self.export_web,
            web: self.web_opts,
            tab: match self.tab {
                InspectorTab::Textures => 0,
                InspectorTab::Materials => 1,
                InspectorTab::Stats => 2,
                InspectorTab::Log => 3,
            },
        };
        self.tunes.set_ui(prefs);
        let settled = self.pending_tune.is_none() && self.busy.is_none() && self.scene_vehicle.is_some() && self.scene_vehicle == self.selected;
        if let (true, Some(scene)) = (settled, &self.scene) {
            let name = scene.name.clone();
            let tune = self.current_tune();
            self.tunes.set_current(&name, tune);
        }
        if self.tunes.is_dirty() && self.last_tune_save.elapsed().as_secs_f32() > 0.75 {
            if let Err(e) = self.tunes.save() {
                self.logs.push((Level::Warn, format!("could not save tunes: {e}")));
            }
            self.last_tune_save = std::time::Instant::now();
        }
    }

    fn reload(&mut self) {
        if let Some(i) = self.selected {
            let mods = self.tuning.values().cloned().collect();
            self.worker.send(Command::LoadVehicle { index: i, opts: self.load_opts, mods, extras: self.extras.clone() });
        }
    }

    fn part_visibility(&self) -> Vec<bool> {
        let Some(s) = &self.scene else { return Vec::new() };
        s.parts.iter().map(|p| self.groups.iter().find(|(g, _, _)| g == &p.group).is_none_or(|(_, _, v)| *v)).collect()
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.set_height(34.0);
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            // Brand: gradient ring + one galley so the two words sit on a shared baseline.
            let (ring, _) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::hover());
            paint_logo_ring(ui.painter(), ring.center(), 10.0);
            ui.add_space(6.0);
            let mut job = egui::text::LayoutJob::default();
            job.append("RPF2", 0.0, egui::TextFormat { font_id: egui::FontId::proportional(18.0), color: Color32::WHITE, extra_letter_spacing: 0.2, ..Default::default() });
            job.append("GLB", 0.0, egui::TextFormat { font_id: egui::FontId::proportional(18.0), color: ACCENT, extra_letter_spacing: 0.2, ..Default::default() });
            ui.label(job);
            ui.add_space(24.0);

            // Secondary actions: same quiet pill as "Export all"; gradient is reserved for Export.
            let shortcut = if cfg!(target_os = "macos") { "Cmd+O" } else { "Ctrl+O" };
            if pill_button(ui, &format!("{}  Open", ic::FOLDER_OPEN), true).on_hover_text(format!("Open a GTA V RPF7 archive, or a .glb / .gltf model to view  ({shortcut})")).clicked() {
                self.open_archive_dialog();
            }
            ui.add_space(4.0);
            if pill_button(ui, &format!("{}  Load keys", ic::KEY), true)
                .on_hover_text("Pick a folder containing gtav_aes_key.dat and/or gtav_ng_key.dat + gtav_ng_decrypt_tables.dat.\nOnly needed for Rockstar-encrypted archives; OPEN archives work without keys.")
                .clicked()
            {
                if let Some(d) = rfd::FileDialog::new().set_title("Folder with GTA V key files").pick_folder() {
                    self.worker.send(Command::LoadKeys(d));
                }
            }
            if self.batch.is_some() {
                ui.add_space(8.0);
                if nav_button(ui, &format!("{}  Cancel batch", ic::XMARK)).clicked() {
                    self.worker.cancel.store(true, Ordering::Relaxed);
                }
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let can_export = self.scene.is_some() && self.busy.is_none();
                // Split button: the chevron opens export modes + optimization settings.
                let chevron = gradient_button(ui, ic::CHEVRON_DOWN, can_export).on_hover_text("Export options: optimized .glb for web games / three.js");
                ui.add_space(2.0);
                let (label, tip) = if self.export_web {
                    (format!("{}  Export web .glb", ic::FILE_EXPORT), "Export an optimized .glb for three.js / web games (visible parts only).\nChange settings with the arrow.")
                } else {
                    (format!("{}  Export .glb", ic::FILE_EXPORT), "Export the previewed vehicle (visible parts only) with embedded PNG textures")
                };
                if gradient_button(ui, &label, can_export).on_hover_text(tip).clicked() {
                    self.export_current(self.export_web);
                }
                if can_export {
                    if let Some(web) = self.export_menu(&chevron) {
                        self.export_current(web);
                    }
                }
                // Batch export only makes sense for multi-model archives; with one model it duplicates Export.
                let n = self.archive.as_ref().map_or(0, |a| a.vehicles.len());
                if n > 1 {
                    ui.add_space(6.0);
                    if pill_button(ui, &format!("{}  Export all {n} models…", ic::LAYER_GROUP), self.busy.is_none())
                        .on_hover_text("Save every model in this archive as its own .glb into a folder you pick.\nUses the current LOD/options. Parts hidden in the viewport are included.")
                        .clicked()
                    {
                        if let Some(folder) = rfd::FileDialog::new().set_title("Export all models to…").pick_folder() {
                            self.worker.send(Command::BatchExport { folder, load: self.load_opts, export: self.current_export_opts(self.export_web) });
                        }
                    }
                }
                ui.add_space(14.0);

                // Live status, like an "updated" indicator.
                if let Some(b) = &self.busy {
                    if let Some((d, t)) = self.batch {
                        ui.label(RichText::new(format!("{d}/{t}")).size(13.0).color(DIM));
                    }
                    ui.label(RichText::new(b).size(13.0).color(DIM));
                    ui.add(egui::Spinner::new().size(14.0).color(ACCENT));
                } else {
                    let (text, color) = match (&self.scene, &self.archive) {
                        (Some(s), _) => (format!("{} ready", s.name), OK),
                        (None, Some(a)) => (format!("{} open", a.name), OK),
                        _ => ("No archive".to_string(), DIM),
                    };
                    ui.label(RichText::new(text).size(13.0).color(DIM));
                    let (dot, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot.center(), 4.0, color);
                }
            });
        });
    }

    fn explorer(&mut self, ui: &mut egui::Ui) {
        let current_tune = self.current_tune();
        // A standalone .glb / .gltf is showing (not a vehicle from the archive).
        let imported = self.scene.is_some() && self.scene_vehicle.is_none();
        if imported && self.archive.is_none() {
            self.model_sidebar(ui);
            return;
        }
        let Some(archive) = &self.archive else {
            let mut collapse = false;
            ui.horizontal_top(|ui| {
                ui.label(RichText::new("No archive").size(18.0).color(Color32::WHITE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    collapse = sidebar_toggle(ui, true, "Collapse sidebar  (Cmd+[)").clicked();
                });
            });
            if collapse {
                let mut p = self.tunes.ui;
                p.left_panel = false;
                self.tunes.set_ui(p);
            }
            ui.label(RichText::new("Drop a dlc.rpf or a .glb model on the window, or press Open.").size(12.5).color(DIM));
            return;
        };
        let plural = |n: usize, w: &str| format!("{n} {w}{}", if n == 1 { "" } else { "s" });
        let mut collapse = false;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(&archive.name).size(18.0).color(Color32::WHITE));
                ui.label(
                    RichText::new(format!("{} · {} · {}", models_summary(&archive.vehicles), plural(archive.archives.len(), "archive"), plural(archive.files.len(), "file")))
                        .size(12.0)
                        .color(DIM),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                collapse = sidebar_toggle(ui, true, "Collapse sidebar  (Cmd+[)").clicked();
            });
        });
        if collapse {
            let mut p = self.tunes.ui;
            p.left_panel = false;
            self.tunes.set_ui(p);
        }
        ui.add_space(6.0);

        let mut select = None;
        let mut reload = false;
        let mut apply_preset: Option<Tune> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;

            // Vehicles, weapons and peds, one section each (Vehicles always shows, even empty).
            let kinds = [(AssetKind::Vehicle, "vehicles", ic::CAR, "Vehicles"), (AssetKind::Weapon, "weapons", ic::CROSSHAIRS, "Weapons"), (AssetKind::Ped, "peds", ic::PERSON, "Peds")];
            let mut first_section = true;
            for (kind, key, icon, title) in kinds {
                let count = archive.vehicles.iter().filter(|v| v.kind == kind).count();
                if count == 0 && kind != AssetKind::Vehicle {
                    continue;
                }
                let only_other = kind == AssetKind::Vehicle && count == 0 && archive.vehicles.iter().any(|v| v.kind != AssetKind::Vehicle);
                if only_other {
                    continue;
                }
                let first = std::mem::take(&mut first_section);
                if !section_header(ui, key, icon, title, Some(count), true, first) {
                    continue;
                }
                if count > 6 {
                    ui.add(egui::TextEdit::singleline(&mut self.filter).id_salt(("filter", key)).hint_text(format!("{}  Filter", ic::SEARCH)).desired_width(f32::INFINITY));
                }
                let f = self.filter.to_ascii_lowercase();
                for (i, v) in archive.vehicles.iter().enumerate().filter(|(_, v)| v.kind == kind) {
                    if !f.is_empty() && !v.name.contains(&f) {
                        continue;
                    }
                    let (meta, hover) = match kind {
                        AssetKind::Vehicle => (
                            [(v.yft_hi.is_some(), "HI"), (v.ytd.is_some(), "YTD"), (v.ytd_hi.is_some(), "+HI")].iter().filter(|x| x.0).map(|x| x.1).collect::<Vec<_>>().join(" · "),
                            "HI: has a _hi.yft high-detail model\nYTD: has a texture dictionary\n+HI: has high-res +hi.ytd textures",
                        ),
                        AssetKind::Weapon => (
                            [(v.yft_hi.is_some(), "HI"), (v.ytd.is_some(), "YTD"), (v.ytd_hi.is_some(), "+HI")].iter().filter(|x| x.0).map(|x| x.1).collect::<Vec<_>>().join(" · "),
                            "HI: has a _hi.ydr high-detail model\nYTD: has a texture dictionary\n+HI: has high-res +hi.ytd textures",
                        ),
                        AssetKind::Ped => (if v.yft.is_some() { "SKEL".to_string() } else { String::new() }, "SKEL: has a skeleton .yft\nPick outfit variations under Outfit once loaded"),
                    };
                    let sel = self.selected == Some(i);
                    let r = vehicle_row(ui, &v.name, &meta, sel).on_hover_text(hover);
                    if r.clicked() && !sel {
                        select = Some(i);
                    }
                }
            }

            // Model / LOD (archive vehicles only; an imported .glb has no game LODs)
            if !imported && section_header(ui, "model", ic::GAUGE, "Model LOD", None, true, false) {
                let lods = [Lod::High, Lod::Medium, Lod::Low];
                let mut idx = lods.iter().position(|l| *l == self.load_opts.lod).unwrap_or(0);
                if segmented(ui, &["High", "Medium", "Low"], &mut idx) {
                    self.load_opts.lod = lods[idx];
                    reload = true;
                }
                // What the level actually is, plus the loaded size (hidden while it reloads).
                ui.add_space(2.0);
                let what = match self.load_opts.lod {
                    Lod::High | Lod::VeryLow => "Full in-game model",
                    Lod::Medium => "Rockstar's mid-distance model",
                    Lod::Low => "Rockstar's far-distance model, very coarse",
                };
                let loaded = self.scene.as_ref().filter(|_| self.busy.is_none() && !reload).map(|s| s.triangle_count());
                let caption = match loaded {
                    Some(t) => format!("{what} · {} triangles", group_digits(t)),
                    None => what.to_string(),
                };
                ui.label(RichText::new(caption).size(11.5).color(DIM));
                // Game LODs are built to be seen from far away. For web exports, High plus the
                // optimizer keeps far more detail at a similar size.
                if self.load_opts.lod != Lod::High {
                    ui.add_space(2.0);
                    if chip(ui, &format!("{}  For web: High + optimized export", ic::WAND))
                        .on_hover_text("Distance LODs lose the interior and small parts up close.\nThe optimizer keeps them and still makes a small file.")
                        .clicked()
                    {
                        self.load_opts.lod = Lod::High;
                        self.export_web = true;
                        reload = true;
                        self.toasts.push((Level::Ok, "High LOD · Export now writes an optimized web .glb".into(), None));
                    }
                }
                if disclosure(ui, "advanced", &format!("{}  Advanced", ic::GEAR)) {
                    ui.indent("adv", |ui| {
                        reload |= ui.checkbox(&mut self.load_opts.prefer_hi_model, RichText::new("Use _hi model for High").size(13.0)).changed();
                        if self.scene.as_ref().is_none_or(|s| s.kind == AssetKind::Vehicle) {
                            reload |= ui.checkbox(&mut self.load_opts.instance_wheels, RichText::new("Instance wheels").size(13.0)).changed();
                            reload |= ui
                                .checkbox(&mut self.load_opts.optimize_wheels, RichText::new("Optimize custom wheels").size(13.0))
                                .on_hover_text("Add-on .ydr wheels are often 100k+ triangles each, placed four times.\nRemoves duplicated back faces (lossless) and simplifies within 0.3 mm.")
                                .changed();
                        }
                        reload |= ui
                            .checkbox(&mut self.load_opts.flip_v, RichText::new("Flip texture V").size(13.0))
                            .on_hover_text("GTA (D3D) and glTF both use a top-left UV origin, so this is normally off.\nEnable only for tools that expect bottom-left UVs.")
                            .changed();
                        ui.checkbox(&mut self.export_opts.vertex_colors, RichText::new("Export vertex colours").size(13.0))
                            .on_hover_text("GTA stores dirt/AO masks in vertex colours; viewers multiply COLOR_0 into the base colour.");
                    });
                }
            }

            if let Some(scene) = self.scene.clone().filter(|_| !imported) {
                let n = self.tunes.presets(&scene.name).len();
                if section_header(ui, "presets", ic::BOOKMARK, "Presets", (n > 0).then_some(n), true, false) {
                    if let Some(t) = presets_ui(ui, &scene, &mut self.tunes, &mut self.preset_name, &current_tune) {
                        apply_preset = Some(t);
                    }
                }
                if scene.kind == AssetKind::Vehicle && section_header(ui, "paint", ic::PALETTE, "Paint", None, true, false) {
                    paint_ui(ui, &scene, &mut self.paint, &mut self.paint_set);
                }
                if !scene.mods.is_empty() {
                    let fitted = self.tuning.len();
                    let (icon, title) = match scene.kind {
                        AssetKind::Vehicle => (ic::WRENCH, "Tuning"),
                        AssetKind::Weapon => (ic::CROSSHAIRS, "Attachments"),
                        AssetKind::Ped => (ic::PERSON, "Outfit"),
                    };
                    if section_header(ui, "tuning", icon, title, Some(fitted), true, false) {
                        reload |= tuning_ui(ui, &scene, &mut self.tuning);
                    }
                }
            }

            if self.scene.as_ref().is_some_and(|s| s.kind == AssetKind::Vehicle) && !imported {
                let fitted = self.extras.wheel.is_some() as usize + self.extras.texture_packs.len();
                if section_header(ui, "addons", ic::LAYER_GROUP, "Add-ons", Some(fitted), true, false) {
                    if addons_ui(ui, &mut self.extras, &self.loose, self.archive_dir.as_deref()) {
                        reload = true;
                    }
                }
            }

            parts_ui(ui, &mut self.groups, &mut self.hover_groups, &mut self.locate, imported, false);

            if section_header(ui, "tree", ic::FOLDER_TREE, "Archive", Some(archive.files.len()), false, false) {
                for (path, enc) in &archive.archives {
                    ui.label(RichText::new(format!("{path}  ·  {enc}")).size(11.5).color(DIM));
                }
                ui.add_space(4.0);
                if let Some(tree) = &self.tree {
                    tree_ui(ui, tree, "", 0, archive, &mut select);
                }
            }
            ui.add_space(8.0);
        });
        if let Some(i) = select {
            self.select_vehicle(i);
        }
        if let Some(t) = apply_preset {
            self.apply_tune(t);
        } else if reload {
            self.reload();
        }
    }

    /// Sidebar for an imported model with no archive open: name, stats and the Parts list.
    fn model_sidebar(&mut self, ui: &mut egui::Ui) {
        let Some(scene) = self.scene.clone() else { return };
        let mut collapse = false;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(&scene.name).size(18.0).color(Color32::WHITE));
                ui.label(
                    RichText::new(format!("glTF model · {} parts · {} triangles", scene.parts.len(), group_digits(scene.triangle_count())))
                        .size(12.0)
                        .color(DIM),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                collapse = sidebar_toggle(ui, true, "Collapse sidebar  (Cmd+[)").clicked();
            });
        });
        if collapse {
            let mut p = self.tunes.ui;
            p.left_panel = false;
            self.tunes.set_ui(p);
        }
        ui.add_space(6.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            parts_ui(ui, &mut self.groups, &mut self.hover_groups, &mut self.locate, true, true);
            ui.add_space(8.0);
        });
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        let tabs = [InspectorTab::Textures, InspectorTab::Materials, InspectorTab::Stats, InspectorTab::Log];
        let errs = self.logs.iter().filter(|(l, _)| *l == Level::Error).count();
        let labels = [
            format!("{} Textures", ic::IMAGE),
            format!("{} Shaders", ic::WAND),
            format!("{} Stats", ic::CHART),
            if errs > 0 { format!("{} Log {errs}", ic::TERMINAL) } else { format!("{} Log", ic::TERMINAL) },
        ];
        let label_refs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
        let mut idx = tabs.iter().position(|t| *t == self.tab).unwrap_or(0);
        let mut collapse = false;
        ui.horizontal(|ui| {
            collapse = sidebar_toggle(ui, false, "Collapse inspector  (Cmd+])").clicked();
            ui.add_space(2.0);
            if segmented(ui, &label_refs, &mut idx) {
                self.tab = tabs[idx];
            }
        });
        if collapse {
            let mut p = self.tunes.ui;
            p.right_panel = false;
            self.tunes.set_ui(p);
        }
        ui.add_space(10.0);
        match self.tab {
            InspectorTab::Textures => self.textures_tab(ui),
            InspectorTab::Materials => self.materials_tab(ui),
            InspectorTab::Stats => self.stats_tab(ui),
            InspectorTab::Log => self.log_tab(ui),
        }
    }

    fn textures_tab(&mut self, ui: &mut egui::Ui) {
        self.tex_cards.clear();
        let Some(scene) = self.scene.clone() else {
            empty_state(ui, ic::IMAGE, "No textures yet", "Load a vehicle to see its texture dictionary.");
            return;
        };
        let replaced = scene.textures.iter().filter(|t| t.replaced.is_some()).count();
        let mut sub = format!("{} bound to shaders", scene.textures.iter().filter(|t| t.used).count());
        if replaced > 0 {
            sub += &format!(" · {replaced} replaced");
        }
        tab_header(ui, &format!("{} textures", scene.textures.len()), &sub);
        hint_line(ui, "Replace with a PNG / JPG, or drop an image onto a card.");

        let mut action: Option<(String, TexAction)> = None;
        let mut open_view: Option<usize> = None;
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let mut thumbs_built = 0;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (i, t) in scene.textures.iter().enumerate() {
                if self.thumbs.len() <= i {
                    self.thumbs.resize(i + 1, None);
                }
                // Fast thumbnails (direct sampling, no full-res resize), at most 3 per frame.
                if self.thumbs[i].is_none() && thumbs_built < 3 {
                    thumbs_built += 1;
                    let (tw, th) = if t.width >= t.height { (144u32, (144 * t.height / t.width.max(1)).max(1)) } else { ((144 * t.width / t.height.max(1)).max(1), 144u32) };
                    let mut px = Vec::with_capacity((tw * th * 4) as usize);
                    for y in 0..th {
                        let sy = (y * t.height / th).min(t.height - 1);
                        for x in 0..tw {
                            let sx = (x * t.width / tw).min(t.width - 1);
                            let o = ((sy * t.width + sx) * 4) as usize;
                            px.extend_from_slice(&t.rgba[o..o + 4]);
                        }
                    }
                    let ci = egui::ColorImage::from_rgba_unmultiplied([tw as usize, th as usize], &px);
                    self.thumbs[i] = Some(ui.ctx().load_texture(format!("thumb_{}_{}_{}", scene.name, t.name, t.replaced.as_deref().unwrap_or("")), ci, egui::TextureOptions::LINEAR));
                }
                let Some(handle) = self.thumbs[i].clone() else {
                    ui.ctx().request_repaint();
                    ui.add_space(96.0);
                    continue;
                };

                let is_target = self.dragging_image;
                let card = egui::Frame::NONE.fill(BG2).corner_radius(12).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_top(|ui| {
                        // Fixed 72×72 thumbnail box so every card's text lines up.
                        let (bx, thumb) = ui.allocate_exact_size(egui::vec2(72.0, 72.0), egui::Sense::click());
                        if thumb.on_hover_cursor(egui::CursorIcon::ZoomIn).on_hover_text("View full size").clicked() {
                            open_view = Some(i);
                        }
                        ui.painter().rect_filled(bx, 10.0, BG0);
                        let sz = handle.size_vec2();
                        let fit = sz * (72.0 / sz.x.max(sz.y).max(1.0));
                        egui::Image::new((handle.id(), fit)).corner_radius(8).paint_at(ui, egui::Rect::from_center_size(bx.center(), fit));
                        ui.add_space(4.0);
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&t.name).strong().color(if t.used { Color32::WHITE } else { Color32::from_gray(170) }));
                                if t.replaced.is_some() {
                                    tag(ui, "REPLACED", ACCENT, true);
                                }
                            });
                            ui.label(RichText::new(format!("{}×{}  ·  {}{}", t.width, t.height, t.format, if t.has_alpha { "  ·  alpha" } else { "" })).small().color(DIM));
                            let src = t.replaced.as_ref().map(|r| format!("from {r}")).unwrap_or_else(|| t.source.clone());
                            ui.label(RichText::new(src).small().color(DIM));
                            if t.used {
                                ui.label(RichText::new("bound to shader").small().color(OK));
                            }
                            ui.add_space(2.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().button_padding = egui::vec2(8.0, 3.0);
                                let small = |txt: String| egui::Button::new(RichText::new(txt).size(12.0)).corner_radius(8);
                                if ui.add(small(format!("{}  Replace", ic::UPLOAD))).on_hover_text("Replace with a PNG / JPG / TGA / BMP image").clicked() {
                                    action = Some((t.name.clone(), TexAction::Replace));
                                }
                                if ui.add(small(format!("{}  PNG", ic::DOWNLOAD))).on_hover_text("Save this texture as PNG (edit it, then Replace)").clicked() {
                                    action = Some((t.name.clone(), TexAction::Save));
                                }
                                if t.replaced.is_some() && ui.add(small(format!("{}  Reset", ic::ROTATE_LEFT))).on_hover_text("Restore the original texture").clicked() {
                                    action = Some((t.name.clone(), TexAction::Reset));
                                }
                            });
                        });
                    });
                });
                let r = card.response.rect;
                if is_target && pointer.is_some_and(|p| r.contains(p)) {
                    ui.painter().rect_filled(r, 12.0, ACCENT.gamma_multiply(0.08));
                    dashed_rounded_rect(ui.painter(), r, 12.0, egui::Stroke::new(1.5, ACCENT));
                }
                self.tex_cards.push((t.name.clone(), r));
                ui.add_space(6.0);
            }
        });

        if let Some(t) = open_view.and_then(|i| scene.textures.get(i)) {
            self.tex_view = Some(t.name.clone());
            self.tex_view_handle = None;
            self.tex_view_zoom = 1.0;
            self.tex_view_pan = egui::Vec2::ZERO;
        }

        if let Some((name, a)) = action {
            self.run_tex_action(&name, a);
        }
    }

    /// Replace / save PNG / reset one texture (shared by the cards and the viewer popup).
    fn run_tex_action(&mut self, name: &str, action: TexAction) {
        let Some(scene) = self.scene.clone() else { return };
        match action {
            TexAction::Replace => {
                if let Some(p) = rfd::FileDialog::new().set_title(format!("Replace {name}")).add_filter("Images", &["png", "jpg", "jpeg", "tga", "bmp"]).pick_file() {
                    self.replace_texture_from(name, p);
                }
            }
            TexAction::Save => {
                if let Some(t) = scene.textures.iter().find(|t| t.name == name) {
                    if let Some(p) = rfd::FileDialog::new().add_filter("PNG image", &["png"]).set_file_name(format!("{name}.png")).save_file() {
                        match rpf2glb::glb::encode_png(t.width, t.height, &t.rgba).map_err(|e| e.to_string()).and_then(|b| std::fs::write(&p, b).map_err(|e| e.to_string())) {
                            Ok(()) => {
                                self.toasts.push((Level::Ok, format!("Saved {}", p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()), None));
                                self.logs.push((Level::Ok, format!("saved {}", p.display())));
                            }
                            Err(e) => self.logs.push((Level::Error, format!("could not save {}: {e}", p.display()))),
                        }
                    }
                }
            }
            TexAction::Reset => {
                self.tex_overrides.remove(&name.to_ascii_lowercase());
                self.apply_texture_overrides();
                self.logs.push((Level::Info, format!("restored original texture {name}")));
            }
        }
    }

    /// Popup with the full-resolution texture, fitted to the window over a checkerboard (shows alpha).
    fn texture_viewer(&mut self, ctx: &egui::Context) {
        let Some(name) = self.tex_view.clone() else { return };
        // Close if the texture is gone (another car loaded); re-upload if its pixels changed.
        let Some(t) = self.scene.as_ref().and_then(|s| s.textures.iter().find(|t| t.name == name)).cloned() else {
            self.tex_view = None;
            self.tex_view_handle = None;
            return;
        };
        let key = Arc::as_ptr(&t.rgba) as usize;
        if self.tex_view_handle.as_ref().is_none_or(|(k, _)| *k != key) {
            let same_size = self.tex_view_handle.as_ref().is_some_and(|(_, h)| h.size() == [t.width as usize, t.height as usize]);
            if !same_size {
                self.tex_view_zoom = 1.0;
                self.tex_view_pan = egui::Vec2::ZERO;
            }
            let ci = egui::ColorImage::from_rgba_unmultiplied([t.width as usize, t.height as usize], &t.rgba);
            // Nearest when magnified so zoomed-in pixels stay crisp; mipmapped linear when shrunk.
            let opts = egui::TextureOptions { magnification: egui::TextureFilter::Nearest, mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
            self.tex_view_handle = Some((key, ctx.load_texture(format!("texview_{name}"), ci, opts)));
        }
        let handle = self.tex_view_handle.as_ref().unwrap().1.clone();
        let info = Some(format!("{}×{}  ·  {}{}", t.width, t.height, t.format, if t.has_alpha { "  ·  alpha" } else { "" }));
        let mut action: Option<TexAction> = None;
        let screen = ctx.content_rect();
        let mut close = false;
        let (mut fit_reset, mut one_to_one) = (false, false);
        // Zoom relative to the texture's real pixels, for the % readout.
        let (zoom_pct, view_w) = {
            let sz = handle.size_vec2();
            let max = egui::vec2(screen.width() * 0.8, screen.height() * 0.75);
            let base = (max.x / sz.x).min(max.y / sz.y).min(4.0);
            (base * self.tex_view_zoom * 100.0, (sz.x * base).max(320.0))
        };
        let resp = egui::Modal::new(egui::Id::unique("texture_viewer"))
            .backdrop_color(Color32::from_black_alpha(170))
            .frame(egui::Frame::NONE.fill(BG2).corner_radius(16).stroke(egui::Stroke::new(1.0, LINE)).inner_margin(egui::Margin::same(14)))
            .show(ctx, |ui| {
                ui.set_width(view_w);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&name).strong().size(15.0).color(Color32::WHITE));
                    if let Some(i) = &info {
                        ui.label(RichText::new(i).small().color(DIM));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let btn = |t: &str| egui::Button::new(RichText::new(t).size(12.0)).corner_radius(8);
                        if ui.add(btn("Close")).on_hover_text("Esc").clicked() {
                            close = true;
                        }
                        if ui.add(btn("1:1")).on_hover_text("Actual pixels").clicked() {
                            one_to_one = true;
                        }
                        if ui.add(btn("Fit")).on_hover_text("Fit to window (double-click)").clicked() {
                            fit_reset = true;
                        }
                        ui.label(RichText::new(format!("{:.0}%", zoom_pct)).small().color(DIM));
                    });
                });
                ui.add_space(8.0);
                let sz = handle.size_vec2();
                let max = egui::vec2(screen.width() * 0.8, screen.height() * 0.75);
                let base = (max.x / sz.x).min(max.y / sz.y).min(4.0);
                let fit = sz * base;
                let view_sz = egui::vec2(fit.x.max(320.0), fit.y.max(200.0));
                let (view, resp) = ui.allocate_exact_size(view_sz, egui::Sense::click_and_drag());
                let (min_z, max_z) = (0.25_f32, (32.0 / base).max(4.0));

                if fit_reset || resp.double_clicked() {
                    self.tex_view_zoom = 1.0;
                    self.tex_view_pan = egui::Vec2::ZERO;
                }
                if one_to_one {
                    self.tex_view_zoom = (1.0 / base).clamp(min_z, max_z);
                    self.tex_view_pan = egui::Vec2::ZERO;
                }
                // Scroll / pinch zooms around the cursor so the pixel under it stays put.
                if let Some(hp) = resp.hover_pos() {
                    let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
                    let factor = pinch * (scroll * 0.0025).exp();
                    if (factor - 1.0).abs() > 1e-4 {
                        let old = self.tex_view_zoom;
                        let new = (old * factor).clamp(min_z, max_z);
                        let rel = hp - view.center() - self.tex_view_pan;
                        self.tex_view_pan += rel * (1.0 - new / old);
                        self.tex_view_zoom = new;
                    }
                }
                if resp.dragged() {
                    self.tex_view_pan += resp.drag_delta();
                }
                let shown = fit * self.tex_view_zoom;
                // Keep at least part of the image on screen.
                let lim = (shown + view_sz) * 0.5 - egui::vec2(40.0, 40.0);
                self.tex_view_pan = self.tex_view_pan.clamp(-lim.max(egui::Vec2::ZERO), lim.max(egui::Vec2::ZERO));
                let img = egui::Rect::from_center_size(view.center() + self.tex_view_pan, shown);
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(if resp.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
                }

                let p = ui.painter().with_clip_rect(view);
                p.rect_filled(view, 10.0, BG0);
                // Checkerboard behind the image (screen-space cells) so transparency is visible.
                let area = img.intersect(view);
                if area.is_positive() {
                    let p = p.with_clip_rect(area);
                    let cell = 12.0;
                    p.rect_filled(area, 0.0, Color32::from_gray(48));
                    let (x0, y0) = ((area.left() - img.left()) / cell, (area.top() - img.top()) / cell);
                    for y in y0.floor() as i32..((area.bottom() - img.top()) / cell).ceil() as i32 {
                        for x in x0.floor() as i32..((area.right() - img.left()) / cell).ceil() as i32 {
                            if (x + y) % 2 == 0 {
                                p.rect_filled(egui::Rect::from_min_size(img.min + egui::vec2(x as f32 * cell, y as f32 * cell), egui::vec2(cell, cell)), 0.0, Color32::from_gray(64));
                            }
                        }
                    }
                    p.image(handle.id(), img, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().button_padding = egui::vec2(8.0, 3.0);
                    let small = |txt: String| egui::Button::new(RichText::new(txt).size(12.0)).corner_radius(8);
                    if ui.add(small(format!("{}  Replace", ic::UPLOAD))).on_hover_text("Replace with a PNG / JPG / TGA / BMP image").clicked() {
                        action = Some(TexAction::Replace);
                    }
                    if ui.add(small(format!("{}  PNG", ic::DOWNLOAD))).on_hover_text("Save this texture as PNG (edit it, then Replace)").clicked() {
                        action = Some(TexAction::Save);
                    }
                    if t.replaced.is_some() && ui.add(small(format!("{}  Reset", ic::ROTATE_LEFT))).on_hover_text("Restore the original texture").clicked() {
                        action = Some(TexAction::Reset);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new("Scroll to zoom · drag to pan · double-click to fit").small().color(DIM));
                    });
                });
            });
        if close || resp.should_close() {
            self.tex_view = None;
            self.tex_view_handle = None;
        } else if let Some(a) = action {
            self.run_tex_action(&name, a);
        }
    }

    fn materials_tab(&mut self, ui: &mut egui::Ui) {
        let Some(scene) = self.scene.clone() else {
            empty_state(ui, ic::WAND, "No shaders yet", "Load a vehicle to inspect its shaders and texture slots.");
            return;
        };
        let (found, total) = scene.materials.iter().flat_map(|m| m.slots.iter()).fold((0, 0), |(f, t), s| (f + matches!(s.status, TextureStatus::Found(_)) as usize, t + 1));
        tab_header(ui, &format!("{} shaders", scene.materials.len()), &format!("{found} of {total} texture slots resolved"));
        progress_bar(ui, if total == 0 { 1.0 } else { found as f32 / total as f32 });
        ui.add_space(4.0);
        let mut f = usize::from(self.shaders_missing_only);
        if segmented(ui, &["All", &format!("Missing {}", total - found)], &mut f) {
            self.shaders_missing_only = f == 1;
        }
        ui.add_space(6.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for m in &scene.materials {
                let missing = m.slots.iter().filter(|s| s.status == TextureStatus::Missing).count();
                if self.shaders_missing_only && missing == 0 {
                    continue;
                }
                egui::Frame::NONE.fill(BG2).corner_radius(12).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&m.shader).size(13.5).color(Color32::WHITE));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let (t, c) = match m.alpha {
                                rpf2glb::scene::AlphaMode::Opaque => ("OPAQUE", DIM),
                                rpf2glb::scene::AlphaMode::Mask(_) => ("MASK", WARN),
                                rpf2glb::scene::AlphaMode::Blend => ("BLEND", Color32::from_rgb(96, 165, 250)),
                            };
                            tag(ui, t, c, true);
                            if m.paint.is_some() {
                                tag(ui, "PAINT", ACCENT, true);
                            }
                        });
                    });
                    ui.label(RichText::new(format!("#{}  ·  metallic {:.2}  ·  roughness {:.2}", m.name.split('_').next().unwrap_or(""), m.metallic, m.roughness)).size(11.5).color(DIM));
                    if m.slots.is_empty() {
                        ui.label(RichText::new("No texture parameters").size(12.0).color(DIM));
                    }
                    for s in &m.slots {
                        ui.horizontal(|ui| {
                            let (icon, col, tip) = match &s.status {
                                TextureStatus::Found(src) => (ic::CIRCLE_CHECK, OK, format!("found in {src}")),
                                TextureStatus::Missing => (ic::CIRCLE_XMARK, ERR, "not in this archive (usually the game's shared vehshare.ytd)".to_string()),
                            };
                            ui.label(RichText::new(icon).size(12.0).color(col)).on_hover_text(tip);
                            ui.label(RichText::new(&s.param).size(12.0).color(DIM));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(RichText::new(&s.texture).size(12.0).color(if s.status == TextureStatus::Missing { Color32::from_rgb(150, 152, 165) } else { TEXT }));
                            });
                        });
                    }
                });
                ui.add_space(6.0);
            }
        });
    }

    fn stats_tab(&mut self, ui: &mut egui::Ui) {
        let mut hovered_part = None;
        self.stats_tab_inner(ui, &mut hovered_part);
        self.hover_parts.extend(hovered_part);
    }

    fn stats_tab_inner(&self, ui: &mut egui::Ui, hovered_part: &mut Option<usize>) {
        let Some(scene) = &self.scene else {
            empty_state(ui, ic::CHART, "No stats yet", "Load a vehicle to see its geometry stats.");
            return;
        };
        let vis = self.part_visibility();
        let (vv, vt) = scene.parts.iter().zip(&vis).filter(|(_, v)| **v).fold((0, 0), |(a, b), (p, _)| (a + p.positions.len(), b + p.triangle_count()));
        let visible_parts = vis.iter().filter(|v| **v).count();
        tab_header(ui, &scene.name, &format!("{} LOD · {} bones", self.load_opts.lod.label(), scene.bones.len()));

        // 2×2 stat tiles.
        let fmt = |n: usize| {
            if n >= 1000 { format!("{:.1}k", n as f32 / 1000.0) } else { n.to_string() }
        };
        let tiles = [
            ("Triangles", fmt(scene.triangle_count()), format!("{} visible", fmt(vt))),
            ("Vertices", fmt(scene.vertex_count()), format!("{} visible", fmt(vv))),
            ("Parts", scene.parts.len().to_string(), format!("{visible_parts} visible")),
            ("Textures", scene.textures.len().to_string(), format!("{} materials", scene.materials.len())),
        ];
        let w = (ui.available_width() - 8.0) / 2.0;
        for row in tiles.chunks(2) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for (label, value, sub) in row {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(w, 70.0), egui::Sense::hover());
                    let p = ui.painter();
                    p.rect(r, 12.0, BG2, egui::Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
                    p.text(r.left_top() + egui::vec2(12.0, 10.0), egui::Align2::LEFT_TOP, label.to_uppercase(), egui::FontId::proportional(10.5), DIM);
                    p.text(r.left_top() + egui::vec2(12.0, 26.0), egui::Align2::LEFT_TOP, value, egui::FontId::proportional(21.0), Color32::WHITE);
                    p.text(r.right_bottom() - egui::vec2(12.0, 10.0), egui::Align2::RIGHT_BOTTOM, sub, egui::FontId::proportional(10.5), DIM);
                }
            });
        }
        ui.add_space(6.0);
        if let Some((mn, mx)) = scene.bounds() {
            field_row(ui, "Size", |ui| ui.label(RichText::new(format!("{:.2} × {:.2} × {:.2} m", mx[0] - mn[0], mx[1] - mn[1], mx[2] - mn[2])).size(13.0)));
        }
        field_row(ui, "Fitted", |ui| ui.label(RichText::new(if scene.applied_mods.is_empty() { "stock".to_string() } else { scene.applied_mods.join(", ") }).size(13.0)));

        ui.add_space(4.0);
        hint_line(ui, "Parts by triangle count");
        let mut parts: Vec<(usize, &rpf2glb::scene::MeshPart, bool)> = scene.parts.iter().zip(vis.iter().copied()).enumerate().map(|(i, (p, v))| (i, p, v)).collect();
        parts.sort_by_key(|(_, p, _)| std::cmp::Reverse(p.triangle_count()));
        let max = parts.first().map(|(_, p, _)| p.triangle_count()).unwrap_or(1).max(1);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (pi, p, on) in parts {
                let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), egui::Sense::hover());
                if resp.hovered() {
                    *hovered_part = Some(pi);
                    ui.painter().rect_filled(r.expand2(egui::vec2(4.0, 0.0)), 6.0, BG2);
                }
                let painter = ui.painter();
                let frac = p.triangle_count() as f32 / max as f32;
                painter.rect_filled(egui::Rect::from_min_size(r.left_bottom() - egui::vec2(0.0, 3.0), egui::vec2(r.width() * frac, 2.0)), 1.0, if on { VIOLET.gamma_multiply(0.7) } else { LINE });
                let col = if on { Color32::from_rgb(210, 212, 222) } else { Color32::from_rgb(90, 92, 104) };
                painter.text(egui::pos2(r.left(), r.center().y - 1.0), egui::Align2::LEFT_CENTER, &p.group, egui::FontId::proportional(12.5), col);
                painter.text(egui::pos2(r.right(), r.center().y - 1.0), egui::Align2::RIGHT_CENTER, fmt(p.triangle_count()), egui::FontId::proportional(12.0), DIM);
                resp.on_hover_text(format!("{}\n{} vertices · {} triangles{}", p.name, p.positions.len(), p.triangle_count(), if on { "" } else { " · hidden" }));
            }
        });
    }

    fn log_tab(&mut self, ui: &mut egui::Ui) {
        let warns = self.logs.iter().filter(|(l, _)| *l == Level::Warn).count();
        let errs = self.logs.iter().filter(|(l, _)| *l == Level::Error).count();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("Conversion log").size(16.0).color(Color32::WHITE));
                ui.label(RichText::new(format!("{} entries", self.logs.len())).size(12.0).color(DIM));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if chip(ui, &format!("{}  Clear", ic::BROOM)).clicked() {
                    self.logs.clear();
                }
                if chip(ui, &format!("{}  Copy", ic::COPY)).clicked() {
                    let text: String = self.logs.iter().map(|(_, m)| format!("{m}\n")).collect();
                    ui.ctx().copy_text(text);
                }
            });
        });
        ui.add_space(6.0);
        segmented(ui, &["All", &format!("Warnings {}", warns + errs), &format!("Errors {errs}")], &mut self.log_filter);
        ui.add_space(6.0);
        let filter = self.log_filter;
        egui::ScrollArea::vertical().auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            for (l, m) in &self.logs {
                let keep = match filter {
                    1 => matches!(l, Level::Warn | Level::Error),
                    2 => *l == Level::Error,
                    _ => true,
                };
                if !keep {
                    continue;
                }
                let (icon, c) = match l {
                    Level::Info => (ic::CIRCLE_INFO, Color32::from_rgb(110, 113, 128)),
                    Level::Warn => (ic::TRIANGLE_WARN, WARN),
                    Level::Error => (ic::CIRCLE_XMARK, ERR),
                    Level::Ok => (ic::CIRCLE_CHECK, OK),
                };
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new(icon).size(11.0).color(c));
                    ui.add(egui::Label::new(RichText::new(m).size(12.0).color(if *l == Level::Info { Color32::from_rgb(196, 198, 208) } else { c })).wrap());
                });
            }
        });
    }

    fn viewport_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            // Camera
            if icon_button(ui, ic::ROTATE_LEFT, "Reset camera  (R · or double-click)").clicked() {
                self.viewport.reset_camera();
            }
            bar_divider(ui);
            // Display
            let s = &mut self.viewport.settings;
            icon_toggle(ui, ic::DRAW_POLYGON, &mut s.wireframe, "Wireframe  (W)");
            icon_toggle(ui, ic::IMAGE, &mut s.textures, "Textures  (T)");
            icon_toggle(ui, ic::GRIP_LINES, &mut s.ground, "Ground, grid & shadow  (G)");
            icon_toggle(ui, ic::BOLT, &mut s.lamps, "Lamps: light up head/tail lights and dash  (L)");
            icon_toggle(ui, ic::CROSSHAIRS, &mut s.inspect, "Inspect: hover parts to identify, click to find in Parts  (I)");
            bar_divider(ui);
            // Lighting
            let mut idx = if s.lighting == LightingPreset::Studio { 0 } else { 1 };
            if mini_segmented(ui, &[(ic::LIGHTBULB, "Studio"), (ic::CIRCLE_HALF, "Rim")], &mut idx) {
                s.lighting = if idx == 0 { LightingPreset::Studio } else { LightingPreset::Rim };
            }
            ui.add_space(2.0);
            let lights = icon_button(ui, ic::SLIDERS, "Lighting levels");
            egui::Popup::from_toggle_button_response(&lights)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .gap(8.0)
                .width(250.0)
                .frame(egui::Frame::NONE.fill(BG1).stroke(egui::Stroke::new(1.0, LINE)).corner_radius(14).inner_margin(egui::Margin::same(14)))
                .show(|ui| {
                    ui.label(RichText::new("Lighting").size(14.0).color(Color32::WHITE));
                    ui.add_space(6.0);
                    field_row(ui, "Reflections", |ui| level_slider(ui, &mut s.ambient, 3.0));
                    field_row(ui, "Key light", |ui| level_slider(ui, &mut s.key, 5.0));
                    field_row(ui, "Rim", |ui| level_slider(ui, &mut s.rim, 3.0));
                    ui.add_space(4.0);
                    if chip(ui, &format!("{}  Defaults", ic::ROTATE_LEFT)).clicked() {
                        let d = crate::viewport::RenderSettings::default();
                        s.ambient = d.ambient;
                        s.key = d.key;
                        s.rim = d.rim;
                    }
                });
        });
    }
}

/// Square icon button (toolbar): hover fades in, press compresses.
fn icon_button(ui: &mut egui::Ui, icon: &str, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(32.0, 30.0), egui::Sense::click());
    let resp = resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand);
    let h = anim_t(ui, resp.id.with("h"), resp.hovered(), 0.12);
    let d = anim_t(ui, resp.id.with("d"), resp.is_pointer_button_down_on(), 0.07);
    let r = rect.shrink(d * 1.5);
    if h > 0.01 {
        ui.painter().rect_filled(r, 9.0, BG2.gamma_multiply(h));
    }
    let col = mix(Color32::from_rgb(190, 192, 204), Color32::WHITE, h);
    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(14.0 - d * 1.5), col);
    resp
}

/// Square icon toggle: the violet "on" state fades in/out; a small pop on click.
fn icon_toggle(ui: &mut egui::Ui, icon: &str, on: &mut bool, tip: &str) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(egui::vec2(32.0, 30.0), egui::Sense::click());
    resp = resp.on_hover_text(format!("{tip}  ·  {}", if *on { "on" } else { "off" })).on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = anim_t(ui, resp.id.with("on"), *on, 0.18);
    let h = anim_t(ui, resp.id.with("h"), resp.hovered(), 0.12);
    let d = anim_t(ui, resp.id.with("d"), resp.is_pointer_button_down_on(), 0.07);
    let r = rect.shrink(d * 1.5);
    let p = ui.painter();
    let fill = mix(BG2.gamma_multiply(h), ON_FILL, t);
    if fill.a() > 0 {
        p.rect(r, 9.0, fill, egui::Stroke::new(1.0, ON_STROKE.gamma_multiply(t)), egui::StrokeKind::Inside);
    }
    let col = mix(mix(DIM, Color32::WHITE, h), ON_ICON, t);
    // Icon "pops" slightly as it turns on.
    let pop = (t * std::f32::consts::PI).sin() * 1.2;
    p.text(r.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(14.0 + pop - d * 1.5), col);
    resp
}

fn bar_divider(ui: &mut egui::Ui) {
    ui.add_space(5.0);
    let (r, _) = ui.allocate_exact_size(egui::vec2(1.0, 18.0), egui::Sense::hover());
    ui.painter().rect_filled(r, 0.0, LINE);
    ui.add_space(5.0);
}

/// Compact content-sized segmented control with a sliding (and resizing) indicator.
fn mini_segmented(ui: &mut egui::Ui, items: &[(&str, &str)], selected: &mut usize) -> bool {
    let font = egui::FontId::proportional(13.0);
    let widths: Vec<f32> = items.iter().map(|(i, l)| ui.painter().layout_no_wrap(format!("{i}  {l}"), font.clone(), TEXT).size().x + 22.0).collect();
    let (rect, bg) = ui.allocate_exact_size(egui::vec2(widths.iter().sum::<f32>() + 6.0, 30.0), egui::Sense::hover());
    ui.painter().rect(rect, 9.0, BG2, egui::Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
    let starts: Vec<f32> = widths.iter().scan(rect.left() + 3.0, |x, w| {
        let s = *x;
        *x += w;
        Some(s)
    }).collect();
    let sel = (*selected).min(items.len() - 1);
    let ix = anim_v(ui, bg.id.with("mini_x"), starts[sel], 0.2);
    let iw = anim_v(ui, bg.id.with("mini_w"), widths[sel], 0.2);
    ui.painter().rect(egui::Rect::from_min_size(egui::pos2(ix, rect.top() + 3.0), egui::vec2(iw, rect.height() - 6.0)), 7.0, ON_FILL, egui::Stroke::new(1.0, ON_STROKE), egui::StrokeKind::Inside);
    let mut changed = false;
    for (i, ((icon, label), w)) in items.iter().zip(&widths).enumerate() {
        let seg = egui::Rect::from_min_size(egui::pos2(starts[i], rect.top() + 3.0), egui::vec2(*w, rect.height() - 6.0));
        let r = ui.interact(seg, ui.scope_id().with(("mini_seg", i, *label)), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let on = *selected == i;
        let h = anim_t(ui, r.id.with("h"), r.hovered() && !on, 0.12);
        let s = anim_t(ui, r.id.with("s"), on, 0.2);
        let col = mix(mix(DIM, Color32::WHITE, h), Color32::from_rgb(220, 205, 255), s);
        ui.painter().text(seg.center(), egui::Align2::CENTER_CENTER, format!("{icon}  {label}"), font.clone(), col);
        if r.clicked() && !on {
            *selected = i;
            changed = true;
        }
    }
    changed
}

/// Full-width slider with a numeric readout (×1.00).
fn level_slider(ui: &mut egui::Ui, v: &mut f32, max: f32) -> bool {
    ui.spacing_mut().slider_width = (ui.available_width() - 44.0).max(60.0);
    let changed = ui.add(egui::Slider::new(v, 0.0..=max).show_value(false)).changed();
    ui.label(RichText::new(format!("{:.1}", *v)).size(12.5).color(TEXT));
    changed
}

/// Set paint from a tune: factory set if it still exists, else custom colours, else set #0.
fn apply_tune_paint(t: &Tune, scene: &Scene, paint: &mut [Paint; 2], set: &mut Option<usize>) {
    if let Some(i) = t.paint_set.filter(|i| *i < scene.paint_sets.len()) {
        let (a, b) = paint_for_set(scene, i);
        *paint = [a, b];
        *set = Some(i);
    } else if let Some([a, b]) = t.paint {
        *paint = [a.into(), b.into()];
        *set = None;
    } else {
        let (a, b) = paint_for_set(scene, 0);
        *paint = [a, b];
        *set = (!scene.paint_sets.is_empty()).then_some(0);
    }
}

/// Presets for the current vehicle. Returns a tune to apply when one is clicked.
fn presets_ui(ui: &mut egui::Ui, scene: &Scene, store: &mut TuneStore, name: &mut String, current: &Tune) -> Option<Tune> {
    let mut apply = None;
    let summary = |t: &Tune| {
        let parts = if t.parts.is_empty() { "stock parts".to_string() } else { format!("{} part(s)", t.parts.len()) };
        let paint = match (t.paint_set, t.paint) {
            (Some(i), _) => scene.paint_sets.get(i).map(|s| s.label()).unwrap_or_else(|| format!("colour set #{i}")),
            (None, Some(_)) => "custom paint".into(),
            _ => "factory paint".into(),
        };
        let tex = if t.textures.is_empty() { String::new() } else { format!(" · {} texture(s)", t.textures.len()) };
        format!("{parts} · {paint}{tex}")
    };
    let row = |ui: &mut egui::Ui, label: &str, sub: &str, active: bool| -> (egui::Response, Option<egui::Response>) {
        let mut del = None;
        let resp = egui::Frame::NONE
            .fill(if active { Color32::from_rgb(40, 32, 66) } else { BG2 })
            .stroke(egui::Stroke::new(1.0, if active { Color32::from_rgb(110, 80, 190) } else { LINE }))
            .corner_radius(10)
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(label).size(13.5).color(Color32::WHITE));
                        ui.label(RichText::new(sub).size(11.0).color(DIM));
                    });
                    if !label.starts_with(ic::ROTATE_LEFT) {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            del = Some(ui.add(egui::Button::new(RichText::new(ic::TRASH).size(12.0).color(DIM)).frame(false)).on_hover_text("Delete preset"));
                        });
                    }
                });
            })
            .response
            .interact(egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        (resp, del)
    };

    let stock = Tune { parts: BTreeMap::new(), paint_set: (!scene.paint_sets.is_empty()).then_some(0), paint: None, textures: BTreeMap::new(), wheel: None, texture_packs: Vec::new() };
    let (r, _) = row(ui, &format!("{}  Stock", ic::ROTATE_LEFT), "factory parts · colour set #0 · no add-ons", *current == stock);
    if r.clicked() {
        apply = Some(stock);
    }
    let mut delete = None;
    for (pname, t) in store.presets(&scene.name) {
        let (r, del) = row(ui, &pname, &summary(&t), *current == t);
        if del.as_ref().is_some_and(|d| d.clicked()) {
            delete = Some(pname.clone());
        } else if r.clicked() {
            apply = Some(t.clone());
        }
    }
    if let Some(d) = delete {
        store.delete_preset(&scene.name, &d);
    }

    ui.horizontal(|ui| {
        let edit = ui.add(egui::TextEdit::singleline(name).hint_text("Preset name, e.g. Track").desired_width(ui.available_width() - 84.0));
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let ok = !name.trim().is_empty();
        if (ui.add_enabled(ok, egui::Button::new(format!("{}  Save", ic::FLOPPY))).on_hover_text("Save the current parts + paint as a preset for this car").clicked() || enter) && ok {
            store.save_preset(&scene.name, name, current.clone());
            name.clear();
        }
    });
    ui.label(RichText::new("Your last setup per car is remembered automatically.").size(11.0).color(DIM));
    apply
}

fn is_model(p: &std::path::Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("glb") || e.eq_ignore_ascii_case("gltf"))
}

/// Parts list: per-category and per-group visibility toggles (shared by vehicles and models).
fn parts_ui(ui: &mut egui::Ui, groups: &mut [(String, PartCategory, bool)], hover: &mut Vec<String>, locate: &mut Option<(String, f64, bool)>, default_open: bool, first: bool) {
    if groups.is_empty() {
        return;
    }
    let hidden = groups.iter().filter(|g| !g.2).count();
    if section_header(ui, "parts", ic::PUZZLE, "Parts", Some(groups.len() - hidden), default_open, first) {
        ui.horizontal(|ui| {
            if chip(ui, "Show all").clicked() {
                groups.iter_mut().for_each(|g| g.2 = true);
            }
            if chip(ui, "Hide all").clicked() {
                groups.iter_mut().for_each(|g| g.2 = false);
            }
            if chip(ui, "Hide glass").clicked() {
                groups.iter_mut().filter(|g| g.1 == PartCategory::Glass).for_each(|g| g.2 = false);
            }
        });
        for cat in PartCategory::ALL {
            let idx: Vec<usize> = groups.iter().enumerate().filter(|(_, g)| g.1 == cat).map(|(i, _)| i).collect();
            if idx.is_empty() {
                continue;
            }
            let all_on = idx.iter().all(|&i| groups[i].2);
            let row = ui.horizontal(|ui| {
                let mut on = all_on;
                if ui.checkbox(&mut on, RichText::new(cat.label()).size(13.5).color(Color32::WHITE)).changed() {
                    idx.iter().for_each(|&i| groups[i].2 = on);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(idx.len().to_string()).size(11.5).color(DIM));
                });
            });
            if row.response.contains_pointer() {
                hover.extend(idx.iter().map(|&i| groups[i].0.clone()));
            }
            ui.indent(cat.label(), |ui| {
                for &i in &idx {
                    let g = &mut groups[i];
                    let r = ui.checkbox(&mut g.2, RichText::new(&g.0).size(12.5).color(Color32::from_rgb(196, 198, 208)));
                    if r.contains_pointer() {
                        hover.push(g.0.clone());
                    }
                    if let Some((lg, t0, pending)) = locate {
                        if *lg == g.0 {
                            if *pending {
                                r.scroll_to_me(Some(egui::Align::Center));
                                *pending = false;
                            }
                            // Fading violet flash behind the row.
                            let age = (ui.input(|i| i.time) - *t0) as f32;
                            let a = (1.0 - age / 2.2).clamp(0.0, 1.0);
                            let pulse = 0.65 + 0.35 * (age * 9.0).cos();
                            let row = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), r.rect.y_range()).expand2(egui::vec2(6.0, 3.0));
                            ui.painter().rect(row, 8.0, VIOLET.gamma_multiply(0.22 * a * pulse), egui::Stroke::new(1.0, VIOLET.gamma_multiply(a)), egui::StrokeKind::Inside);
                            hover.push(g.0.clone());
                            ui.ctx().request_repaint();
                        }
                    }
                }
            });
        }
    }
}

fn tune_extras(t: &Tune) -> Extras {
    Extras {
        wheel: t.wheel.as_ref().map(std::path::PathBuf::from).filter(|p| p.is_file()),
        texture_packs: t.texture_packs.iter().map(std::path::PathBuf::from).filter(|p| p.is_file()).collect(),
    }
}

/// Loose .ydr / .ytd files in `dir` and its subfolders (depth ≤ 4).
fn discover_addons(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    fn walk(d: &std::path::Path, depth: usize, out: &mut Vec<std::path::PathBuf>) {
        if depth > 4 || out.len() > 300 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(d) else { return };
        let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if name.starts_with('.') {
                continue;
            }
            if p.is_dir() {
                walk(&p, depth + 1, out);
            } else if p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("ydr") || e.eq_ignore_ascii_case("ytd")) {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, 0, &mut out);
    out
}

/// Readable label for an add-on path relative to the archive folder.
fn addon_label(p: &std::path::Path, base: Option<&std::path::Path>) -> String {
    let rel = base.and_then(|b| p.strip_prefix(b).ok()).unwrap_or(p);
    let mut parts: Vec<String> = rel.iter().map(|c| c.to_string_lossy().into_owned()).collect();
    let file = parts.pop().unwrap_or_default();
    let stem = std::path::Path::new(&file).file_stem().map(|s| s.to_string_lossy().replace('_', " ")).unwrap_or_default();
    if p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("ytd")) && !parts.is_empty() {
        parts.join(" · ")
    } else {
        stem
    }
}

/// Wheels + vinyl dropdowns. Returns true when the selection changed.
fn addons_ui(ui: &mut egui::Ui, extras: &mut Extras, loose: &[std::path::PathBuf], base: Option<&std::path::Path>) -> bool {
    let mut changed = false;
    let is = |p: &std::path::Path, e: &str| p.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case(e));
    field_row(ui, "Wheels", |ui| {
        let text = extras.wheel.as_deref().map(|p| addon_label(p, base)).unwrap_or_else(|| "Stock".into());
        egui::ComboBox::from_id_salt("addon_wheel")
            .selected_text(RichText::new(text).color(if extras.wheel.is_some() { ACCENT } else { TEXT }))
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                if ui.selectable_label(extras.wheel.is_none(), "Stock").clicked() && extras.wheel.is_some() {
                    extras.wheel = None;
                    changed = true;
                }
                for p in loose.iter().filter(|p| is(p, "ydr")) {
                    let sel = extras.wheel.as_deref() == Some(p.as_path());
                    if ui.selectable_label(sel, addon_label(p, base)).on_hover_text(p.display().to_string()).clicked() && !sel {
                        extras.wheel = Some(p.clone());
                        changed = true;
                    }
                }
                if ui.selectable_label(false, format!("{}  Browse…", ic::FOLDER_OPEN)).clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("Wheel drawable", &["ydr"]).pick_file() {
                        extras.wheel = Some(p);
                        changed = true;
                    }
                }
            });
    });
    field_row(ui, "Vinyl", |ui| {
        let current = extras.texture_packs.first().cloned();
        let text = current.as_deref().map(|p| addon_label(p, base)).unwrap_or_else(|| "None".into());
        egui::ComboBox::from_id_salt("addon_vinyl")
            .selected_text(RichText::new(text).color(if current.is_some() { ACCENT } else { TEXT }))
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                if ui.selectable_label(current.is_none(), "None").clicked() && current.is_some() {
                    extras.texture_packs.clear();
                    changed = true;
                }
                for p in loose.iter().filter(|p| is(p, "ytd")) {
                    let sel = current.as_deref() == Some(p.as_path());
                    if ui.selectable_label(sel, addon_label(p, base)).on_hover_text(p.display().to_string()).clicked() && !sel {
                        extras.texture_packs = vec![p.clone()];
                        changed = true;
                    }
                }
                if ui.selectable_label(false, format!("{}  Browse…", ic::FOLDER_OPEN)).clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("Texture dictionary", &["ytd"]).pick_file() {
                        extras.texture_packs = vec![p];
                        changed = true;
                    }
                }
            });
    });
    hint_line(ui, "Drop a .ydr (wheels) or .ytd (vinyl / texture pack) on the window to fit it.");
    changed
}

/// One pill: `‹ | name  [i/n] | ›`. The arrows step (wrapping), the middle opens a list.
/// Returns the picked index (0 = stock) when the user changes it.
fn tuning_stepper(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, text: &str, idx: usize, n: usize, list: impl FnOnce(&mut egui::Ui, &mut Option<usize>)) -> Option<usize> {
    const H: f32 = 30.0;
    const ARROW_W: f32 = 30.0;
    let fitted = idx > 0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), H), egui::Sense::hover());
    let id = ui.make_persistent_id(id);
    let left = egui::Rect::from_min_size(rect.min, egui::vec2(ARROW_W, H));
    let right = egui::Rect::from_min_size(egui::pos2(rect.right() - ARROW_W, rect.top()), egui::vec2(ARROW_W, H));
    let mid = egui::Rect::from_min_max(egui::pos2(left.right(), rect.top()), egui::pos2(right.left(), rect.bottom()));
    let l = ui.interact(left, id.with("l"), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let r = ui.interact(right, id.with("r"), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let m = ui.interact(mid, id.with("m"), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&m));

    let p = ui.painter();
    // Body: one pill, a soft accent edge when a part is fitted.
    let hm = anim_t(ui, id.with("hm"), m.hovered() || open, 0.12);
    let fit_t = anim_t(ui, id.with("fit"), fitted, 0.2);
    p.rect_filled(rect, H / 2.0, mix(BG2, BG3, hm * 0.6));
    p.rect_stroke(rect, H / 2.0, egui::Stroke::new(1.0, mix(LINE, ACCENT.gamma_multiply(0.55), fit_t)), egui::StrokeKind::Inside);

    // Arrow halves: own hover fill clipped to the pill's rounded ends.
    for (resp, zone, icon, round) in [(&l, left, ic::CHEVRON_LEFT, true), (&r, right, ic::CHEVRON_RIGHT, false)] {
        let h = anim_t(ui, resp.id.with("h"), resp.hovered(), 0.12);
        let d = anim_t(ui, resp.id.with("d"), resp.is_pointer_button_down_on(), 0.07);
        if h > 0.01 {
            let cr = if round {
                egui::CornerRadius { nw: (H / 2.0) as u8, sw: (H / 2.0) as u8, ne: 0, se: 0 }
            } else {
                egui::CornerRadius { ne: (H / 2.0) as u8, se: (H / 2.0) as u8, nw: 0, sw: 0 }
            };
            p.rect_filled(zone.shrink(1.0), cr, BG3.gamma_multiply(h));
        }
        let nudge = if round { -d * 1.5 } else { d * 1.5 };
        let col = mix(DIM, Color32::WHITE, h);
        p.text(zone.center() + egui::vec2(nudge, 0.0), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(11.0), col);
    }
    // Hairline dividers between arrows and the name.
    for x in [left.right(), right.left()] {
        p.line_segment([egui::pos2(x, rect.top() + 8.0), egui::pos2(x, rect.bottom() - 8.0)], egui::Stroke::new(1.0, LINE));
    }

    // Counter badge (right of the name), then the name, truncated to fit.
    let badge_txt = format!("{idx}/{n}");
    let badge_g = p.layout_no_wrap(badge_txt, egui::FontId::monospace(11.0), mix(DIM, ACCENT, fit_t));
    let badge = egui::Rect::from_min_size(egui::pos2(mid.right() - 10.0 - badge_g.size().x - 14.0, mid.center().y - 9.0), egui::vec2(badge_g.size().x + 14.0, 18.0));
    p.rect_filled(badge, 9.0, mix(BG1, ACCENT.gamma_multiply(0.14), fit_t));
    p.galley(badge.center() - badge_g.size() / 2.0, badge_g, Color32::WHITE);

    let name_w = (badge.left() - mid.left() - 20.0).max(10.0);
    let mut job = egui::text::LayoutJob::single_section(text.to_string(), egui::TextFormat::simple(egui::FontId::proportional(13.0), mix(TEXT, ACCENT, fit_t)));
    job.wrap = egui::text::TextWrapping { max_width: name_w, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let name_g = ui.fonts_mut(|f| f.layout_job(job));
    p.galley(egui::pos2(mid.left() + 12.0, mid.center().y - name_g.size().y / 2.0), name_g, Color32::WHITE);

    let mut pick = None;
    if n > 0 {
        if l.clicked() {
            pick = Some((idx + n) % (n + 1));
        }
        if r.clicked() {
            pick = Some((idx + 1) % (n + 1));
        }
    }
    egui::Popup::from_toggle_button_response(&m)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
        .align(egui::RectAlign::BOTTOM_START)
        .gap(6.0)
        .width(rect.width())
        .frame(egui::Frame::NONE.fill(BG1).stroke(egui::Stroke::new(1.0, LINE)).corner_radius(12).inner_margin(egui::Margin::same(6)))
        .show(|ui| {
            ui.set_min_width(rect.width() - 12.0);
            egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| list(ui, &mut pick));
        });
    pick
}

/// One stepper per tuning slot (Stock or a kit part). Returns true when the selection changed.
fn tuning_ui(ui: &mut egui::Ui, scene: &Scene, tuning: &mut BTreeMap<String, String>) -> bool {
    let mut changed = false;
    // Slots in kit order.
    let mut slots: Vec<&str> = Vec::new();
    for m in &scene.mods {
        if !slots.contains(&m.kind.as_str()) {
            slots.push(&m.kind);
        }
    }
    let prefix = format!("{}_", scene.name.to_ascii_lowercase());
    // Weapons fit their weapons.meta default; peds wear variation 000.
    let stock = match scene.kind {
        AssetKind::Vehicle => "Stock",
        AssetKind::Weapon | AssetKind::Ped => "Default",
    };
    let pretty = |m: &rpf2glb::modkit::ModPart| {
        let n = m.display_name();
        let stripped = n.to_ascii_lowercase().strip_prefix(&prefix).map(|s| s.to_string());
        match stripped {
            Some(s) if n.eq_ignore_ascii_case(&m.model) => s.replace('_', " "),
            _ => n,
        }
    };
    for slot in slots {
        field_row(ui, &slot_label(slot), |ui| {
            let current = tuning.get(slot).cloned();
            // 0 = stock, 1..=n = kit parts in order; arrows wrap around (GTA-style).
            let options: Vec<&rpf2glb::modkit::ModPart> = scene.mods.iter().filter(|m| m.kind == slot).collect();
            let n = options.len();
            let idx = current.as_deref().and_then(|c| options.iter().position(|m| m.model == c)).map(|i| i + 1).unwrap_or(0);
            let text = if idx == 0 { stock.to_string() } else { pretty(options[idx - 1]) };
            let hover_of = |m: &rpf2glb::modkit::ModPart| match scene.kind {
                AssetKind::Vehicle => format!("{}  ·  attaches to {}  ·  hides {:?}", m.model, m.bone, m.turn_off_bones),
                AssetKind::Weapon => format!("{}  ·  attaches to {}", m.model, m.bone),
                AssetKind::Ped => m.model.clone(),
            };
            match tuning_stepper(ui, ("tune", slot), &text, idx, n, |ui, pick| {
                ui.spacing_mut().item_spacing.y = 2.0;
                if ui.selectable_label(idx == 0, stock).clicked() {
                    *pick = Some(0);
                }
                for (i, m) in options.iter().enumerate() {
                    if ui.selectable_label(idx == i + 1, pretty(m)).on_hover_text(hover_of(m)).clicked() {
                        *pick = Some(i + 1);
                    }
                }
            }) {
                Some(i) if i != idx => {
                    match i {
                        0 => tuning.remove(slot),
                        i => tuning.insert(slot.to_string(), options[i - 1].model.clone()),
                    };
                    changed = true;
                }
                _ => {}
            }
        });
    }
    ui.horizontal(|ui| {
        let n = tuning.len();
        let none = if scene.kind == AssetKind::Vehicle { "All stock" } else { "All default" };
        ui.label(RichText::new(if n == 0 { none.to_string() } else { format!("{n} changed · included in export") }).size(11.5).color(DIM));
        if n > 0 {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if chip(ui, "Reset").clicked() {
                    tuning.clear();
                    changed = true;
                }
            });
        }
    });
    changed
}

fn paint_ui(ui: &mut egui::Ui, scene: &Scene, paint: &mut [Paint; 2], set: &mut Option<usize>) {
    if !scene.paint_sets.is_empty() {
        field_row(ui, "Factory", |ui| {
            let text = match set {
                Some(i) => format!("#{i}  {}", scene.paint_sets[*i].label()),
                None => "Custom".into(),
            };
            egui::ComboBox::from_id_salt("paint_set").selected_text(text).width(ui.available_width()).show_ui(ui, |ui| {
                for (i, ps) in scene.paint_sets.iter().enumerate() {
                    if ui.selectable_label(*set == Some(i), format!("#{i}  {}", ps.label())).on_hover_text(format!("indices {:?} (primary, secondary, pearl, wheel)", ps.indices)).clicked() {
                        *set = Some(i);
                        let (a, b) = paint_for_set(scene, i);
                        *paint = [a, b];
                    }
                }
            });
        });
    }
    for (slot, label) in [(0usize, "Primary"), (1, "Secondary")] {
        field_row(ui, label, |ui| {
            let mut c = paint[slot].to_srgb8();
            ui.spacing_mut().interact_size = egui::vec2(34.0, 26.0);
            if ui.color_edit_button_srgb(&mut c).changed() {
                paint[slot] = Paint::from_srgb8(c[0], c[1], c[2], paint[slot].metallic, paint[slot].roughness);
                *set = None;
            }
            let name = (0..=159u8).find_map(|i| gta_color(i).filter(|(_, p)| p.to_srgb8() == paint[slot].to_srgb8()).map(|(n, _)| n.to_string())).unwrap_or_else(|| {
                let [r, g, b] = paint[slot].to_srgb8();
                format!("#{r:02X}{g:02X}{b:02X}")
            });
            egui::ComboBox::from_id_salt(("palette", slot)).selected_text(name).width(ui.available_width()).height(360.0).show_ui(ui, |ui| {
                for idx in 0..=159u8 {
                    if let Some((name, p)) = gta_color(idx) {
                        let [r, g, b] = p.to_srgb8();
                        ui.horizontal(|ui| {
                            let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                            ui.painter().rect_filled(rect, 4.0, Color32::from_rgb(r, g, b));
                            if ui.selectable_label(false, format!("{idx}  {name}")).clicked() {
                                paint[slot] = p;
                                *set = None;
                            }
                        });
                    }
                }
            });
        });
    }
    let mut gloss = 1.0 - paint[0].roughness;
    let mut metal = paint[0].metallic;
    let a = field_row(ui, "Gloss", |ui| percent_slider(ui, &mut gloss));
    let b = field_row(ui, "Metallic", |ui| percent_slider(ui, &mut metal));
    if a || b {
        for p in paint.iter_mut() {
            p.roughness = 1.0 - gloss;
            p.metallic = metal;
        }
        *set = None;
    }
    ui.label(RichText::new("Colours approximate the stock game palette.").size(11.0).color(Color32::from_rgb(100, 103, 116)));
}

fn tree_ui(ui: &mut egui::Ui, node: &TreeNode, path: &str, depth: usize, archive: &ArchiveSummary, select: &mut Option<usize>) {
    for (name, child) in &node.children {
        let p = format!("{path}/{name}");
        if child.children.is_empty() {
            if let Some((fi, size, is_res)) = child.file {
                let lower = name.to_ascii_lowercase();
                let veh = archive.vehicles.iter().position(|v| v.files().any(|f| f == fi));
                let color = if veh.is_some() {
                    ACCENT
                } else if is_res {
                    Color32::from_gray(200)
                } else {
                    Color32::from_gray(150)
                };
                let resp = ui.selectable_label(false, RichText::new(format!("{name}  ")).color(color).small()).on_hover_text(format!("{}\n{} bytes{}", archive.files[fi].path, size, if is_res { " · resource" } else { "" }));
                if resp.clicked() && (lower.ends_with(".yft") || lower.ends_with(".ytd")) {
                    *select = veh;
                }
            }
        } else {
            let label = if child.file.is_some() { format!("[rpf] {name}") } else { format!("{name}/") };
            egui::CollapsingHeader::new(label).id_salt(&p).default_open(depth < 1).show(ui, |ui| {
                tree_ui(ui, child, &p, depth + 1, archive, select);
            });
        }
    }
}

impl App {
    /// Toasts slide up and fade in at the bottom centre, hold, then fade out.
    fn draw_toasts(&mut self, ctx: &egui::Context) {
        if self.toasts.is_empty() {
            return;
        }
        let now = ctx.input(|i| i.time);
        for t in &mut self.toasts {
            t.2.get_or_insert(now);
        }
        const HOLD: f64 = 3.0;
        self.toasts.retain(|t| now - t.2.unwrap_or(now) < HOLD + 0.4);
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("toasts")));
        let screen = ctx.content_rect();
        let mut y = screen.bottom() - 46.0;
        for (level, text, t0) in self.toasts.iter().rev().take(4) {
            let age = (now - t0.unwrap_or(now)) as f32;
            let appear = 1.0 - (1.0 - (age / 0.25).clamp(0.0, 1.0)).powi(3);
            let vanish = 1.0 - ((age - HOLD as f32) / 0.35).clamp(0.0, 1.0);
            let a = appear * vanish;
            let (icon, col) = match level {
                Level::Error => (ic::CIRCLE_XMARK, ERR),
                Level::Warn => (ic::TRIANGLE_WARN, WARN),
                _ => (ic::CIRCLE_CHECK, OK),
            };
            let g = painter.layout_no_wrap(text.clone(), egui::FontId::proportional(13.5), Color32::WHITE.gamma_multiply(a));
            let size = egui::vec2(g.size().x + 54.0, 40.0);
            let r = egui::Rect::from_center_size(egui::pos2(screen.center().x, y - size.y * 0.5 + (1.0 - appear) * 14.0), size);
            painter.rect_filled(r.translate(egui::vec2(0.0, 6.0)).expand(2.0), 14.0, Color32::from_black_alpha((90.0 * a) as u8));
            painter.rect(r, 12.0, BG1.gamma_multiply(a), egui::Stroke::new(1.0, mix(LINE, col, 0.35).gamma_multiply(a)), egui::StrokeKind::Inside);
            painter.text(egui::pos2(r.left() + 20.0, r.center().y), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(14.0), col.gamma_multiply(a));
            painter.galley(egui::pos2(r.left() + 36.0, r.center().y - g.size().y * 0.5), g, Color32::WHITE.gamma_multiply(a));
            y -= (size.y + 8.0) * appear.max(0.3);
        }
        ctx.request_repaint();
    }
}

impl eframe::App for App {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.tunes.is_dirty() {
            let _ = self.tunes.save();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll();
        self.draw_toasts(ui.ctx());
        self.handle_drops(ui.ctx());
        self.texture_viewer(ui.ctx());
        self.hover_groups.clear();
        self.hover_parts.clear();
        if let Some((_, t0, _)) = &self.locate {
            if ui.input(|i| i.time) - *t0 > 2.4 {
                self.locate = None;
            }
        }
        if ui.ctx().input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::O)) {
            self.open_archive_dialog();
        }

        // Panel toggles: Cmd+[ left, Cmd+] right, F focus mode (both).
        let mut prefs = self.tunes.ui;
        if ui.ctx().input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::OpenBracket)) {
            prefs.left_panel = !prefs.left_panel;
        }
        if ui.ctx().input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::CloseBracket)) {
            prefs.right_panel = !prefs.right_panel;
        }
        if !ui.ctx().egui_wants_keyboard_input() && ui.ctx().input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F)) {
            let any = prefs.left_panel || prefs.right_panel;
            prefs.left_panel = !any;
            prefs.right_panel = !any;
        }
        self.tunes.set_ui(prefs);
        if !ui.ctx().egui_wants_keyboard_input() {
            let vs = &mut self.viewport.settings;
            let keys = [(egui::Key::W, 0), (egui::Key::T, 1), (egui::Key::G, 2), (egui::Key::L, 3), (egui::Key::I, 4)];
            for (k, n) in keys {
                if ui.ctx().input_mut(|i| i.consume_key(egui::Modifiers::NONE, k)) {
                    let b = match n {
                        0 => &mut vs.wireframe,
                        1 => &mut vs.textures,
                        2 => &mut vs.ground,
                        3 => &mut vs.lamps,
                        _ => &mut vs.inspect,
                    };
                    *b = !*b;
                }
            }
            if ui.ctx().input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::R)) {
                self.viewport.reset_camera();
            }
        }
        self.remember_tune();

        let panel = |m: i8| egui::Frame::NONE.fill(BG0).inner_margin(egui::Margin::same(m));
        // No rules between header/status and content: the cards float on the backdrop.
        egui::Panel::top("toolbar").show_separator_line(false).frame(egui::Frame::NONE.fill(BG0).inner_margin(egui::Margin { left: 20, right: 20, top: 12, bottom: 4 })).show(ui, |ui| self.toolbar(ui));

        egui::Panel::bottom("status").show_separator_line(false).frame(egui::Frame::NONE.fill(BG0).inner_margin(egui::Margin::symmetric(18, 7))).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Keys: {}", self.keys)).small().color(DIM));
                if let Some((l, m)) = self.logs.last() {
                    ui.label(RichText::new("·").small().color(DIM));
                    let c = match l {
                        Level::Error => ERR,
                        Level::Warn => WARN,
                        Level::Ok => OK,
                        Level::Info => DIM,
                    };
                    ui.label(RichText::new(m).small().color(c));
                }
            });
        });
        let (show_left, show_right) = (self.tunes.ui.left_panel, self.tunes.ui.right_panel);
        if show_left {
            egui::Panel::left("explorer").resizable(true).default_size(310.0).min_size(230.0).show_separator_line(false).frame(panel(10)).show(ui, |ui| {
                card().corner_radius(18).inner_margin(egui::Margin::same(14)).show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    self.explorer(ui)
                });
            });
        } else {
            egui::Panel::left("explorer_rail").resizable(false).exact_size(66.0).show_separator_line(false).frame(panel(10)).show(ui, |ui| {
                let all = [
                    (ic::CAR, "Vehicles", "vehicles"),
                    (ic::GAUGE, "Model LOD", "model"),
                    (ic::BOOKMARK, "Presets", "presets"),
                    (ic::PALETTE, "Paint", "paint"),
                    (ic::WRENCH, "Tuning", "tuning"),
                    (ic::PUZZLE, "Parts", "parts"),
                ];
                // An imported model only has Parts (plus Vehicles when an archive is also open).
                let imported = self.scene.is_some() && self.scene_vehicle.is_none();
                let has_archive = self.archive.is_some();
                let items: Vec<_> = all.into_iter().filter(|(_, _, k)| !imported || *k == "parts" || (has_archive && *k == "vehicles")).collect();
                let icons: Vec<(&str, &str)> = items.iter().map(|(i, t, _)| (*i, *t)).collect();
                if let Some(hit) = rail(ui, true, "Expand sidebar  (Cmd+[)", &icons) {
                    if let Some(i) = hit {
                        // Open the panel with that section expanded.
                        let id = egui::Id::unique(("sidebar_section", items[i].2));
                        ui.data_mut(|d| d.insert_persisted(id, true));
                    }
                    let mut p = self.tunes.ui;
                    p.left_panel = true;
                    self.tunes.set_ui(p);
                }
            });
        }
        if show_right {
            egui::Panel::right("inspector").resizable(true).default_size(350.0).min_size(250.0).show_separator_line(false).frame(panel(10)).show(ui, |ui| {
                card().corner_radius(18).inner_margin(egui::Margin::same(14)).show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    self.inspector(ui)
                });
            });
        } else {
            egui::Panel::right("inspector_rail").resizable(false).exact_size(66.0).show_separator_line(false).frame(panel(10)).show(ui, |ui| {
                let tabs = [InspectorTab::Textures, InspectorTab::Materials, InspectorTab::Stats, InspectorTab::Log];
                let items = [(ic::IMAGE, "Textures"), (ic::WAND, "Shaders"), (ic::CHART, "Stats"), (ic::TERMINAL, "Log")];
                if let Some(hit) = rail(ui, false, "Expand inspector  (Cmd+])", &items) {
                    if let Some(i) = hit {
                        self.tab = tabs[i];
                    }
                    let mut p = self.tunes.ui;
                    p.right_panel = true;
                    self.tunes.set_ui(p);
                }
            });
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(BG0).inner_margin(egui::Margin { left: 2, right: 2, top: 10, bottom: 10 })).show(ui, |ui| {
            // The 3D view *is* the card: it fills it edge to edge, corners are masked round,
            // and the controls float on top.
            let rect = ui.available_rect_before_wrap();
            let vis = self.part_visibility();
            self.viewport.paint = self.paint;
            self.viewport.highlight = match &self.scene {
                Some(sc) => {
                    let mut h: Vec<usize> = sc.parts.iter().enumerate().filter(|(_, p)| self.hover_groups.contains(&p.group)).map(|(i, _)| i).collect();
                    h.extend(self.hover_parts.iter().copied());
                    h
                }
                None => Vec::new(),
            };
            let loading_now = self.busy.as_deref().is_some_and(|b| b.starts_with("Loading"));
            self.viewport.loading = loading_now;
            let ev = self.viewport.show(ui, &vis);
            // Loading indicator: full loader when switching cars, a small pill when updating.
            let loading = self.busy.as_deref().is_some_and(|b| b.starts_with("Loading"));
            let t_load = anim_t(ui, egui::Id::unique("loading_overlay"), loading, 0.2);
            if t_load > 0.01 {
                let switching = self.scene.is_none() || self.scene_vehicle != self.selected;
                let time = ui.input(|i| i.time) as f32;
                let label = self.busy.clone().unwrap_or_else(|| "Loading…".into());
                let p = ui.painter();
                if switching {
                    // Dim only when there is a car on screen to cover.
                    if self.scene.is_some() {
                        p.rect_filled(rect, 18.0, Color32::from_black_alpha((140.0 * t_load) as u8));
                    }
                    let name = label.trim_start_matches("Loading ").trim_end_matches('…').to_string();
                    let c = rect.center() - egui::vec2(0.0, 28.0);
                    let rise = (1.0 - t_load) * 8.0;
                    paint_spinner(p, c + egui::vec2(0.0, rise), 18.0, time, t_load);
                    p.text(c + egui::vec2(0.0, 44.0 + rise), egui::Align2::CENTER_CENTER, format!("Loading {name}"), egui::FontId::proportional(16.0), Color32::WHITE.gamma_multiply(t_load));
                    p.text(c + egui::vec2(0.0, 66.0 + rise), egui::Align2::CENTER_CENTER, "Reading model, textures and parts", egui::FontId::proportional(12.0), DIM.gamma_multiply(t_load));
                    // Indeterminate progress track.
                    let track = egui::Rect::from_center_size(c + egui::vec2(0.0, 92.0 + rise), egui::vec2(160.0, 3.0));
                    p.rect_filled(track, 2.0, Color32::from_white_alpha((16.0 * t_load) as u8));
                    let phase = (time * 0.9).fract();
                    let x0 = track.left() + track.width() * ((phase * 1.4 - 0.4).clamp(0.0, 1.0));
                    let x1 = track.left() + track.width() * ((phase * 1.4).clamp(0.0, 1.0));
                    if x1 - x0 > 1.0 {
                        paint_gradient_pill(p, egui::Rect::from_x_y_ranges(x0..=x1, track.y_range()), &GRADIENT, (255.0 * t_load) as u8);
                    }
                } else {
                    let g = p.layout_no_wrap("Updating…".into(), egui::FontId::proportional(12.5), Color32::WHITE);
                    let r = egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.top() + 84.0 - (1.0 - t_load) * 8.0), egui::vec2(g.size().x + 48.0, 30.0));
                    p.rect(r, 15.0, Color32::from_rgba_unmultiplied(17, 18, 22, (225.0 * t_load) as u8), egui::Stroke::new(1.0, LINE.gamma_multiply(t_load)), egui::StrokeKind::Inside);
                    paint_spinner(p, egui::pos2(r.left() + 18.0, r.center().y), 7.0, time, t_load);
                    p.galley_with_override_text_color(egui::pos2(r.left() + 32.0, r.center().y - g.size().y * 0.5), g, Color32::WHITE.gamma_multiply(t_load));
                }
                ui.ctx().request_repaint();
            }
            if ev.zone_clicked {
                self.open_archive_dialog();
            }
            if let (Some(pi), Some(scene)) = (ev.part_clicked, self.scene.clone()) {
                // Reveal the part in the sidebar: open panel + Parts section, scroll, flash.
                let group = scene.parts[pi].group.clone();
                let mut prefs = self.tunes.ui;
                prefs.left_panel = true;
                self.tunes.set_ui(prefs);
                ui.data_mut(|d| d.insert_persisted(egui::Id::unique(("sidebar_section", "parts")), true));
                self.locate = Some((group, ui.input(|i| i.time), true));
                ui.ctx().request_repaint();
            }

            paint_corner_masks(ui.painter(), rect, 18.0, BG0);
            ui.painter().rect_stroke(rect, 18.0, egui::Stroke::new(1.0, LINE), egui::StrokeKind::Inside);

            // Viewport toolbar: only once a vehicle is loaded (fades + slides in).
            let show_bar = anim_t(ui, egui::Id::unique("viewport_bar_visible"), self.scene.is_some(), 0.25);
            if show_bar > 0.01 {
                let bar_rect = egui::Rect::from_min_size(rect.min + egui::vec2(12.0, 12.0 - (1.0 - show_bar) * 10.0), egui::vec2(rect.width() - 24.0, 40.0));
                let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(bar_rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
                bar.multiply_opacity(show_bar);
                if self.scene.is_none() {
                    bar.disable(); // fading out: not interactive
                }
                egui::Frame::NONE
                    .fill(Color32::from_rgba_unmultiplied(17, 18, 22, 215))
                    .stroke(egui::Stroke::new(1.0, LINE))
                    .corner_radius(14)
                    .inner_margin(egui::Margin::symmetric(6, 4))
                    .show(&mut bar, |ui| self.viewport_bar(ui));
            }

            if let Some(scene) = &self.scene {
                let p = ui.painter();
                let bl = rect.left_bottom() + egui::vec2(20.0, -18.0);
                p.text(bl - egui::vec2(0.0, 20.0), egui::Align2::LEFT_BOTTOM, &scene.name, egui::FontId::proportional(22.0), Color32::WHITE);
                p.text(
                    bl,
                    egui::Align2::LEFT_BOTTOM,
                    if self.scene_vehicle.is_none() {
                        format!("{} triangles · {} parts · glTF model", scene.triangle_count(), scene.parts.len())
                    } else {
                        format!("{} triangles · {} parts · {} LOD", scene.triangle_count(), scene.parts.len(), self.load_opts.lod.label())
                    },
                    egui::FontId::proportional(12.5),
                    DIM,
                );
            }
        });
    }
}
