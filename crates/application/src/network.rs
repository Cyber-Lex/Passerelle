//! Fenêtre des outils réseau.
use crate::{app::Action, art, files::Host};
use coeur::{Session, session::Kind};
use connexions::reseau::{Line, Local, Tool, networks, run};
use eframe::egui::{self, Color32, Key, ScrollArea, TextEdit, Ui};
use tokio::{
    sync::mpsc::{UnboundedReceiver, error::TryRecvError, unbounded_channel},
    task::AbortHandle,
};

pub struct Network {
    pub host: String,
    pub open: bool,
    ports: String,
    /// Adresses à balayer, et réseaux proposés.
    range: String,
    local: Vec<Local>,
    mac: String,
    tool: Tool,
    rows: Vec<(Vec<String>, Option<bool>)>,
    status: String,
    failed: bool,
    running: Option<(AbortHandle, UnboundedReceiver<Line>)>,
}

impl Default for Network {
    fn default() -> Self {
        Self {
            host: String::new(),
            open: false,
            ports: "22, 80, 443, 3389, 5900".into(),
            range: String::new(),
            local: Vec::new(),
            mac: String::new(),
            tool: Tool::Ping,
            rows: Vec::new(),
            status: String::new(),
            failed: false,
            running: None,
        }
    }
}

impl Network {
    fn stop(&mut self) {
        if let Some((task, _)) = self.running.take() {
            task.abort();
        }
    }

    fn start(&mut self, host: &Host) {
        self.stop();
        self.clear();
        let (to, mut results) = unbounded_channel();
        let (shown, lines) = unbounded_channel();
        let target = match self.tool {
            Tool::Devices => &self.range,
            Tool::Wake => &self.mac,
            _ => &self.host,
        };
        let work = run(self.tool, target.clone(), self.ports.clone(), to);
        let ctx = host.ctx.clone();
        let task = host.runtime.spawn(async move {
            let relay = async {
                while let Some(line) = results.recv().await {
                    let _ = shown.send(line);
                    ctx.request_repaint();
                }
            };
            tokio::join!(work, relay);
            drop(shown);
            ctx.request_repaint();
        });
        self.running = Some((task.abort_handle(), lines));
    }

    pub fn wake(&mut self, mac: String, host: &Host) {
        (self.mac, self.tool, self.open) = (mac, Tool::Wake, true);
        self.start(host);
    }

    fn clear(&mut self) {
        self.rows.clear();
        self.status.clear();
        self.failed = false;
    }

    fn receive(&mut self) {
        let Some((_, lines)) = &mut self.running else {
            return;
        };
        loop {
            match lines.try_recv() {
                Ok(Line::Row(cells, good)) => self.rows.push((cells, good)),
                Ok(Line::Status(s)) => self.status = s,
                Ok(Line::Failed(s)) => (self.status, self.failed) = (s, true),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.running = None;
                    return;
                }
            }
        }
    }

    pub fn show(&mut self, host: &Host, todo: &mut Vec<Action>) {
        self.receive();
        let mut open = self.open;
        egui::Window::new("Outils réseau")
            .open(&mut open)
            .default_pos([320.0, 130.0])
            .default_size([560.0, 380.0])
            .collapsible(false)
            .show(&host.ctx, |ui| self.content(ui, host, todo));
        self.open = open;
        if !open {
            self.stop();
        }
    }

    fn content(&mut self, ui: &mut Ui, host: &Host, todo: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            for (tool, label) in Tool::ALL {
                if ui.selectable_label(self.tool == tool, label).clicked() && self.tool != tool {
                    self.stop();
                    self.clear();
                    self.tool = tool;
                    if tool == Tool::Devices {
                        self.local = networks();
                        if let Some(first) = self.local.first().filter(|_| self.range.is_empty()) {
                            self.range = first.range();
                        }
                    }
                }
            }
        });
        ui.horizontal(|ui| {
            let field = |ui: &mut Ui, text: &mut String, hint: &str, width: f32| {
                let r = ui.add(
                    TextEdit::singleline(text)
                        .hint_text(hint)
                        .desired_width(width),
                );
                r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
            };
            let mut go = match self.tool {
                Tool::Devices => {
                    let go = field(ui, &mut self.range, "192.168.1.0/24", 170.0);
                    egui::ComboBox::from_id_salt("réseaux")
                        .selected_text("Mes réseaux")
                        .show_ui(ui, |ui| {
                            for n in &self.local {
                                let text = format!("{} ({})", n.range(), n.name);
                                ui.selectable_value(&mut self.range, n.range(), text);
                            }
                        });
                    go
                }
                Tool::Wake => field(ui, &mut self.mac, "00:11:22:33:44:55", 230.0),
                _ => field(ui, &mut self.host, "Nom ou adresse", 230.0),
            };
            if self.tool == Tool::Ports {
                go |= field(ui, &mut self.ports, "22, 80, 8000-8010", 170.0);
            }
            if self.running.is_some() {
                ui.spinner();
                if ui.button("Arrêter").clicked() {
                    self.stop();
                }
            } else if ui.button("Lancer").clicked() || go {
                self.start(host);
            }
        });
        ui.separator();
        let columns = self.tool.columns();
        ScrollArea::vertical()
            .auto_shrink(false)
            .stick_to_bottom(true)
            .max_height(ui.available_height() - 34.0)
            .show(ui, |ui| {
                egui::Grid::new(("réseau", columns[0]))
                    .num_columns(columns.len() + 1)
                    .striped(true)
                    .show(ui, |ui| {
                        if !self.rows.is_empty() {
                            ui.label("");
                            for c in columns {
                                ui.weak(*c);
                            }
                            ui.end_row();
                        }
                        for (cells, good) in &self.rows {
                            match good {
                                Some(true) => art::icon(ui, "✅", 14.0),
                                Some(false) => art::icon(ui, "⚠️", 14.0),
                                None => ui.label(""),
                            };
                            for c in cells {
                                ui.label(c);
                            }
                            if self.tool == Tool::Devices {
                                ui.menu_button("Ouvrir…", |ui| device_menu(ui, cells, todo));
                            }
                            ui.end_row();
                        }
                    });
            });
        ui.separator();
        // Sur une seule ligne : une seconde ferait grandir la fenêtre à chaque image.
        let color = if self.failed {
            ui.visuals().error_fg_color
        } else {
            Color32::PLACEHOLDER
        };
        ui.add(egui::Label::new(egui::RichText::new(&self.status).color(color)).truncate());
    }
}

/// Ce qu'on peut faire d'une machine trouvée : adresse, nom, adresse MAC, services.
fn device_menu(ui: &mut Ui, cells: &[String], todo: &mut Vec<Action>) {
    for kind in [Kind::Ssh, Kind::Rdp, Kind::Vnc, Kind::Web] {
        if ui
            .button(format!("Nouvelle session {}…", kind.label()))
            .clicked()
        {
            todo.push(Action::Draft(Box::new(Session {
                kind,
                name: cells[1].clone(),
                host: cells[0].clone(),
                mac: cells[2].clone(),
                ..Default::default()
            })));
        }
    }
    ui.separator();
    if ui.button("Copier l'adresse").clicked() {
        ui.ctx().copy_text(cells[0].clone());
    }
}
