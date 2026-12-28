//! Fenêtre des mini-serveurs HTTP et TFTP. La fermer les arrête.
use crate::{art, files::Host};
use connexions::{
    reseau::Line,
    serveurs::{Kind, serve},
};
use eframe::egui::{self, DragValue, RichText, ScrollArea};
use std::{collections::VecDeque, path::PathBuf};
use tokio::{
    sync::mpsc::{UnboundedReceiver, unbounded_channel},
    task::AbortHandle,
};

/// Demandes gardées à l'écran.
const LOG: usize = 500;

struct Server {
    kind: Kind,
    port: u16,
    writable: bool,
    running: Option<(AbortHandle, UnboundedReceiver<Line>)>,
    addresses: String,
    problem: String,
}

pub struct Servers {
    pub open: bool,
    folder: Option<PathBuf>,
    list: [Server; 2],
    log: VecDeque<(bool, String)>,
}

impl Default for Servers {
    fn default() -> Self {
        let server = |kind, port| Server {
            kind,
            port,
            writable: false,
            running: None,
            addresses: String::new(),
            problem: String::new(),
        };
        Self {
            open: false,
            folder: None,
            list: [server(Kind::Http, 8080), server(Kind::Tftp, 69)],
            log: VecDeque::new(),
        }
    }
}

impl Server {
    fn stop(&mut self) {
        if let Some((task, _)) = self.running.take() {
            task.abort();
        }
        self.addresses.clear();
    }

    fn start(&mut self, folder: PathBuf, host: &Host) {
        self.stop();
        self.problem.clear();
        let (to, mut events) = unbounded_channel();
        let (shown, lines) = unbounded_channel();
        let work = serve(self.kind, folder, self.port, self.writable, to);
        let ctx = host.ctx.clone();
        let task = host.runtime.spawn(async move {
            let relay = async {
                while let Some(line) = events.recv().await {
                    let _ = shown.send(line);
                    ctx.request_repaint();
                }
            };
            tokio::join!(work, relay);
        });
        self.running = Some((task.abort_handle(), lines));
    }

    fn receive(&mut self, log: &mut VecDeque<(bool, String)>) {
        while let Some(Ok(line)) = self.running.as_mut().map(|r| r.1.try_recv()) {
            match line {
                Line::Status(s) => self.addresses = s,
                Line::Failed(s) => {
                    self.problem = s;
                    self.stop();
                }
                Line::Row(cells, good) => log.push_back((good == Some(true), cells.join("   "))),
            }
        }
    }
}

impl Servers {
    pub fn show(&mut self, host: &Host) {
        for s in &mut self.list {
            s.receive(&mut self.log);
        }
        self.log.drain(..self.log.len().saturating_sub(LOG));
        let mut open = self.open;
        egui::Window::new("Mini-serveurs HTTP et TFTP")
            .open(&mut open)
            .default_pos([320.0, 130.0])
            .default_size([540.0, 400.0])
            .collapsible(false)
            .show(&host.ctx, |ui| self.content(ui, host));
        self.open = open;
        if !open {
            self.list.iter_mut().for_each(Server::stop);
        }
    }

    fn content(&mut self, ui: &mut egui::Ui, host: &Host) {
        let busy = self.list.iter().any(|s| s.running.is_some());
        ui.horizontal(|ui| {
            ui.label("Dossier prêté");
            let choose = egui::Button::new("Choisir…");
            if ui.add_enabled(!busy, choose).clicked()
                && let Some(folder) = rfd::FileDialog::new().pick_folder()
            {
                self.folder = Some(folder);
            }
            match &self.folder {
                Some(f) => ui.label(f.display().to_string()),
                None => ui.weak("aucun"),
            };
        });
        ui.colored_label(
            ui.visuals().warn_fg_color,
            "Sans mot de passe ni chiffrement : tout le réseau local peut lire ce dossier. Les fichiers cachés ne sont pas montrés.",
        );
        for s in &mut self.list {
            ui.separator();
            let on = s.running.is_some();
            ui.horizontal(|ui| {
                let name = if s.kind == Kind::Http { "HTTP" } else { "TFTP" };
                ui.label(RichText::new(name).strong());
                ui.add_enabled_ui(!on, |ui| {
                    ui.label("Port");
                    ui.add(DragValue::new(&mut s.port).range(1..=65535));
                    if s.kind == Kind::Tftp {
                        ui.checkbox(&mut s.writable, "Accepter de nouveaux fichiers")
                            .on_hover_text("Jamais de remplacement d'un fichier existant");
                    }
                });
                if on {
                    if ui.button("Arrêter").clicked() {
                        s.stop();
                    }
                } else {
                    let start = egui::Button::new("Démarrer");
                    let r = ui.add_enabled(self.folder.is_some(), start);
                    if r.on_disabled_hover_text("Choisissez d'abord un dossier")
                        .clicked()
                        && let Some(folder) = self.folder.clone()
                    {
                        s.start(folder, host);
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                for a in s.addresses.lines() {
                    if ui.link(a).on_hover_text("Copier").clicked() {
                        ui.ctx().copy_text(a.into());
                    }
                }
            });
            if !s.problem.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color, &s.problem);
            }
        }
        ui.separator();
        ScrollArea::vertical()
            .auto_shrink(false)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for (good, line) in &self.log {
                    ui.horizontal(|ui| {
                        art::icon(ui, if *good { "✅" } else { "⚠️" }, 14.0);
                        ui.label(line);
                    });
                }
                if self.log.is_empty() {
                    ui.weak("Les demandes reçues s'affichent ici.");
                }
            });
    }
}
