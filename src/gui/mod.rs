//! Native desktop UI for pablock, built with egui (no webview).
//! Visual language: Vercel's Geist design system (tokens in `theme.rs`).

mod app;
mod brand;
mod chrome;
mod icons;
mod prefs;
mod project_icon;
#[cfg(test)]
mod snapshots;
mod theme;
mod widgets;

pub fn run() -> anyhow::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("pablock")
            .with_app_id("pablock")
            .with_decorations(false)
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([880.0, 560.0])
            .with_icon(brand::window_icon().unwrap_or_default()),
        ..Default::default()
    };
    eframe::run_native(
        "pablock",
        options,
        Box::new(|cc| {
            theme::install_fonts(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(app::PablockApp::new(&cc.egui_ctx)))
        }),
    )
    .map_err(|e| anyhow::anyhow!("failed to start the desktop UI: {e}"))
}
