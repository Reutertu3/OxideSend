#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(target_os = "android"))]
fn main() -> eframe::Result {
    use eframe::egui::ViewportBuilder;
    if oxidesend_app::hand_over() {
        return Ok(());
    }
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default();
    oxidesend_app::run(eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("OxideSend")
            .with_app_id("oxidesend")
            .with_inner_size([980.0, 680.0])
            .with_min_inner_size([360.0, 480.0])
            .with_icon(icon),
        ..Default::default()
    })
}

// Android starts in android_main instead.
#[cfg(target_os = "android")]
fn main() {}
