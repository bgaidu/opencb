#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod archive;
mod backup;
mod i18n;
mod manifest;
mod paths;
mod restore;
mod service;
#[cfg(test)]
mod tests;
mod util;

pub const APP_NAME: &str = "opencode备份还原助手";
pub const APP_VERSION: &str = env!("APP_VERSION");
pub const AUTHOR: &str = "bgaidu";
pub const REPO_URL: &str = "https://github.com/bgaidu/opencb";

fn load_icon() -> egui::IconData {
    let bytes = include_bytes!("../AppIcon.ico");
    match image::load_from_memory_with_format(bytes, image::ImageFormat::Ico) {
        Ok(img) => {
            let rgba = img.to_rgba8();
            let (width, height) = rgba.dimensions();
            egui::IconData {
                rgba: rgba.into_raw(),
                width,
                height,
            }
        }
        Err(_) => egui::IconData {
            rgba: vec![255, 255, 255, 255],
            width: 1,
            height: 1,
        },
    }
}

fn main() -> eframe::Result {
    let title = format!("{APP_NAME} {APP_VERSION}");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([980.0, 720.0])
            .with_min_inner_size([760.0, 520.0])
            .with_title(title.as_str())
            .with_icon(load_icon()),
        ..Default::default()
    };

    eframe::run_native(
        &title,
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc)))),
    )
}
