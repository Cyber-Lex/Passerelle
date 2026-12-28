//! Menu de l'application sur Mac. « Quitter » passe par Passerelle, qui demande confirmation si une connexion est active.
use eframe::egui;
use muda::{
    Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu,
    accelerator::{Accelerator, CMD_OR_CTRL, Code},
};
use std::sync::atomic::{AtomicBool, Ordering};
use winit::platform::macos::EventLoopBuilderExtMacOS;

static QUIT: AtomicBool = AtomicBool::new(false);

pub fn quit_requested() -> bool {
    QUIT.swap(false, Ordering::Relaxed)
}

pub fn replace_default(options: &mut eframe::NativeOptions) {
    options.event_loop_builder = Some(Box::new(|b| {
        b.with_default_menu(false);
    }));
}

pub fn install(ctx: &egui::Context) -> muda::Result<()> {
    let quit = Accelerator::new(CMD_OR_CTRL, Code::KeyQ);
    let items = Submenu::with_items(
        "Passerelle",
        true,
        &[
            &PredefinedMenuItem::hide(Some("Masquer Passerelle")),
            &PredefinedMenuItem::hide_others(Some("Masquer les autres")),
            &PredefinedMenuItem::show_all(Some("Tout afficher")),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::minimize(Some("Réduire")),
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("quitter", "Quitter Passerelle", true, Some(quit)),
        ],
    )?;
    let menu = Menu::with_items(&[&items])?;
    menu.init_for_nsapp();
    // Le menu doit vivre autant que l'application.
    std::mem::forget(menu);
    let ctx = ctx.clone();
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
        if e.id() == "quitter" {
            QUIT.store(true, Ordering::Relaxed);
            ctx.request_repaint();
        }
    })));
    Ok(())
}
