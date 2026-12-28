//! Passerelle : terminal et connexions distantes.
#![cfg_attr(windows, windows_subsystem = "windows")]
mod app;
mod art;
mod desktop;
mod dialogs;
mod editor;
mod files;
mod keys;
#[cfg(target_os = "macos")]
mod menu;
mod network;
mod servers;
mod tab;
mod terminal;
mod theme;
mod view;

use eframe::egui;

pub fn icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/icone.png")).unwrap_or_default()
}

impl eframe::App for app::App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        #[cfg(target_os = "macos")]
        if menu::quit_requested() {
            self.todo.push(app::Action::Quit);
        }
        self.window(ui);
    }
    fn on_exit(&mut self) {
        self.finish();
    }
}

fn main() -> eframe::Result {
    let viewport = egui::ViewportBuilder::default()
        .with_title("Passerelle")
        // Sous Linux, relie la fenêtre à `passerelle.desktop`, donc à son icône.
        .with_app_id("passerelle")
        .with_inner_size([1180.0, 768.0])
        .with_min_inner_size([860.0, 520.0])
        .with_icon(icon())
        .with_fullsize_content_view(true)
        .with_titlebar_shown(false)
        .with_title_shown(false);
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions {
        viewport,
        // Ailleurs que sur Mac, Ctrl+C doit rester l'interruption du terminal.
        clipboard_shortcuts: cfg!(target_os = "macos"),
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    menu::replace_default(&mut options);
    eframe::run_native(
        "Passerelle",
        options,
        Box::new(|c| {
            #[cfg(target_os = "macos")]
            menu::install(&c.egui_ctx)?;
            Ok(Box::new(app::App::new(&c.egui_ctx)?))
        }),
    )
}
