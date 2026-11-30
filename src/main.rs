//! RPF2GLB: standalone GTA V vehicle viewer / glTF exporter.

// Windows release builds are GUI apps: no console window behind the main window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod icons;
mod tunes;
mod ui;
mod viewport;
mod worker;

use eframe::egui;

fn main() -> anyhow::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RPF2GLB")
            .with_app_id("RPF2GLB")
            .with_inner_size([1500.0, 920.0])
            .with_min_inner_size([980.0, 600.0])
            .with_drag_and_drop(true)
            .with_icon(std::sync::Arc::new(egui::IconData { rgba: rpf2glb::branding::app_icon_rgba(512), width: 512, height: 512 })),
        renderer: eframe::Renderer::Glow,
        // The 3D viewport renders straight into egui's framebuffer, so it needs depth + MSAA.
        depth_buffer: 24,
        multisampling: 4,
        ..Default::default()
    };
    eframe::run_native("RPF2GLB", options, Box::new(|cc| Ok(Box::new(ui::App::new(cc)))))
        .map_err(|e| anyhow::anyhow!("failed to start the UI: {e}"))
}
