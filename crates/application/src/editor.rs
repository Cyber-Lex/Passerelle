//! Éditeur de session : types en haut, réglages de base, puis onglets détaillés.
use crate::{
    app::Action,
    art,
    theme::{ACCENT, TAB_COLORS},
};
use coeur::{
    Session,
    session::{Audio, Colors, Flow, Kind, Parity, Profile, Proxy, Tunnel, TunnelKind},
};
use eframe::egui::{
    self, Align, Color32, ComboBox, Grid, Key, RichText, ScrollArea, Sense, TextEdit, Ui, vec2,
};

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Main,
    Network,
    Expert,
    Bookmark,
}

pub struct Editor {
    s: Session,
    new: bool,
    port: String,
    password: String,
    page: Page,
    problem: String,
    devices: Vec<String>,
    icons: bool,
}

fn uses_ssh(k: Kind) -> bool {
    matches!(k, Kind::Ssh | Kind::Sftp)
}
fn has_network(k: Kind) -> bool {
    matches!(
        k,
        Kind::Ssh | Kind::Sftp | Kind::Telnet | Kind::Rdp | Kind::Vnc
    )
}
fn has_password(k: Kind) -> bool {
    matches!(
        k,
        Kind::Ssh | Kind::Sftp | Kind::Rdp | Kind::Vnc | Kind::Ftp | Kind::S3
    )
}

#[cfg(windows)]
fn devices() -> Vec<String> {
    connexions::console::ports()
}

#[cfg(unix)]
fn devices() -> Vec<String> {
    let mut all: Vec<_> = std::fs::read_dir("/dev")
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| {
            if cfg!(target_os = "macos") {
                n.starts_with("cu.")
            } else {
                n.starts_with("ttyUSB") || n.starts_with("ttyACM")
            }
        })
        .map(|n| format!("/dev/{n}"))
        .collect();
    all.sort();
    all
}

fn text(ui: &mut Ui, label: &str, value: &mut String, hint: &str) {
    let l = ui.label(label);
    ui.add(
        TextEdit::singleline(value)
            .hint_text(hint)
            .desired_width(f32::INFINITY),
    )
    .labelled_by(l.id);
    ui.end_row();
}

fn check(ui: &mut Ui, value: &mut bool, label: &str) {
    ui.label("");
    ui.checkbox(value, label);
    ui.end_row();
}

fn path(ui: &mut Ui, label: &str, value: &mut String, hint: &str, folder: bool) {
    let l = ui.label(label);
    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
        if ui.button("Choisir…").clicked() {
            let d = rfd::FileDialog::new();
            let found = if folder {
                d.pick_folder()
            } else {
                d.set_directory(systeme::home().join(".ssh")).pick_file()
            };
            if let Some(p) = found {
                *value = p.to_string_lossy().into();
            }
        }
        ui.add(
            TextEdit::singleline(value)
                .hint_text(hint)
                .desired_width(f32::INFINITY),
        )
        .labelled_by(l.id);
    });
    ui.end_row();
}

fn choice<T: Copy + PartialEq>(ui: &mut Ui, label: &str, value: &mut T, all: &[(T, &str)]) {
    let l = ui.label(label);
    let current = all.iter().find(|a| a.0 == *value).map_or("", |a| a.1);
    ComboBox::from_id_salt(label)
        .selected_text(current)
        .width(200.0)
        .show_ui(ui, |ui| {
            for (v, name) in all {
                ui.selectable_value(value, *v, *name);
            }
        })
        .response
        .labelled_by(l.id);
    ui.end_row();
}

fn number(ui: &mut Ui, value: &mut i64, max: i64) {
    ui.add(egui::DragValue::new(value).range(0..=max).speed(1.0));
}

fn form(ui: &mut Ui, id: &str, content: impl FnOnce(&mut Ui)) {
    Grid::new(id)
        .num_columns(2)
        .min_col_width(150.0)
        .spacing(vec2(14.0, 9.0))
        .show(ui, content);
}

fn warning(ui: &mut Ui, text: &str) {
    ui.label("⚠️");
    ui.add(egui::Label::new(RichText::new(text).color(Color32::from_rgb(226, 134, 30))).wrap());
    ui.end_row();
}

/// Réglages d'un tunnel, sur une ligne.
pub fn tunnel_row(ui: &mut Ui, t: &mut Tunnel) {
    let kinds = [
        (TunnelKind::Local, "Local"),
        (TunnelKind::Remote, "Distant"),
        (TunnelKind::Dynamic, "Dynamique (SOCKS)"),
    ];
    let name = kinds.iter().find(|k| k.0 == t.kind).map_or("", |k| k.1);
    ComboBox::from_id_salt("type")
        .selected_text(name)
        .width(150.0)
        .show_ui(ui, |ui| {
            for (k, name) in kinds {
                ui.selectable_value(&mut t.kind, k, name);
            }
        });
    number(ui, &mut t.listen_port, 65535);
    if t.kind != TunnelKind::Dynamic {
        ui.label("→");
        ui.add(TextEdit::singleline(&mut t.host).desired_width(200.0));
        number(ui, &mut t.port, 65535);
    }
}

const KEY_HINT: &str = "Agent ou clés par défaut";
const SHELL_HINT: &str = if cfg!(windows) {
    "PowerShell"
} else {
    "Shell de connexion"
};

impl Editor {
    pub fn new(s: Session, new: bool) -> Self {
        Self {
            port: s.port.map(|p| p.to_string()).unwrap_or_default(),
            s,
            new,
            password: String::new(),
            page: Page::Main,
            problem: String::new(),
            devices: devices(),
            icons: false,
        }
    }

    /// Vrai si la session est enregistrable et son mot de passe rangé.
    fn commit(&mut self) -> Result<(), String> {
        let s = &mut self.s;
        s.port = match self.port.trim() {
            "" => None,
            p => Some(p.parse().map_err(|_| format!("Port invalide : « {p} »"))?),
        };
        s.validate().map_err(|e| e.to_string())?;
        if !has_password(s.kind) {
            self.password.clear();
            s.saved_password = false;
        }
        if !self.password.is_empty() {
            if uses_ssh(s.kind) && s.user.is_empty() {
                return Err("Indiquez l'utilisateur pour enregistrer son mot de passe.".into());
            }
            systeme::trousseau::set(&s.id, &self.password)?;
            s.saved_password = true;
        } else if !s.saved_password && !self.new {
            systeme::trousseau::delete(&s.id)?;
        }
        Ok(())
    }

    /// Faux quand la fenêtre se ferme.
    pub fn show(&mut self, ctx: &egui::Context, todo: &mut Vec<Action>) -> bool {
        let mut open = true;
        crate::dialogs::modal(ctx, "editeur").show(ctx, |ui| {
            ui.set_width(740.0);
            self.kinds(ui);
            ui.separator();
            ui.add_space(4.0);
            ui.strong(format!("Réglages {} de base", self.s.kind.label()));
            ui.add_space(2.0);
            self.basic(ui);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let label = format!("Réglages {} avancés", self.s.kind.label());
                ui.selectable_value(&mut self.page, Page::Main, label);
                if has_network(self.s.kind) {
                    ui.selectable_value(&mut self.page, Page::Network, "Réseau");
                }
                if uses_ssh(self.s.kind) {
                    ui.selectable_value(&mut self.page, Page::Expert, "SSH expert");
                }
                ui.selectable_value(&mut self.page, Page::Bookmark, "Signet");
            });
            ui.separator();
            ScrollArea::vertical()
                .id_salt("pages")
                .auto_shrink(false)
                .max_height(270.0)
                .min_scrolled_height(270.0)
                .show(ui, |ui| match self.page {
                    Page::Main => form(ui, "avances", |ui| self.main(ui)),
                    Page::Network => self.network(ui),
                    Page::Expert => form(ui, "expert", |ui| self.expert(ui)),
                    Page::Bookmark => self.bookmark(ui),
                });
            ui.separator();
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let go =
                    egui::Button::new(RichText::new("Enregistrer et ouvrir").color(Color32::WHITE))
                        .fill(ACCENT);
                let start = ui.add(go).clicked()
                    || self.page != Page::Bookmark && ui.input(|i| i.key_pressed(Key::Enter));
                let save = ui.button("Enregistrer").clicked();
                if ui.button("Annuler").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    open = false;
                } else if start || save {
                    match self.commit() {
                        Ok(()) => {
                            todo.push(Action::Save(Box::new(self.s.clone()), start));
                            open = false;
                        }
                        Err(e) => self.problem = e,
                    }
                }
                ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                    ui.colored_label(ui.visuals().error_fg_color, &self.problem);
                });
            });
        });
        open
    }

    fn kinds(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            for k in crate::view::kinds(self.s.kind) {
                let (rect, r) = ui.allocate_exact_size(vec2(64.0, 62.0), Sense::click());
                let on = self.s.kind == k;
                crate::view::tile(ui, rect, &r, on, false);
                let icon = egui::Rect::from_center_size(
                    rect.center_top() + vec2(0.0, 24.0),
                    vec2(32.0, 32.0),
                );
                art::paint(ui.painter(), icon, art::kind(k));
                crate::view::caption(ui, rect.center_bottom() - vec2(0.0, 11.0), k.label());
                crate::view::name(&r, k.label(), on);
                if r.clicked() {
                    self.s.kind = k;
                    self.page = Page::Main;
                }
            }
        });
    }

    fn basic(&mut self, ui: &mut Ui) {
        let s = &mut self.s;
        form(ui, "base", |ui| match s.kind {
            Kind::Shell => text(ui, "Commande au démarrage", &mut s.command, SHELL_HINT),
            Kind::Web => text(ui, "Adresse *", &mut s.host, "https://exemple.fr"),
            Kind::Serial => {
                ui.label("Port série *");
                ui.horizontal(|ui| {
                    let shown = if s.device.is_empty() {
                        "Choisir…"
                    } else {
                        &s.device
                    }
                    .to_string();
                    ComboBox::from_id_salt("port série")
                        .selected_text(shown)
                        .width(260.0)
                        .show_ui(ui, |ui| {
                            for d in &self.devices {
                                ui.selectable_value(&mut s.device, d.clone(), d);
                            }
                        });
                    ui.label("Vitesse *");
                    ComboBox::from_id_salt("vitesse")
                        .selected_text(s.baud.to_string())
                        .show_ui(ui, |ui| {
                            for b in [
                                1200, 2400, 4800, 9600, 19200, 38400, 57600, 115_200, 230_400,
                            ] {
                                ui.selectable_value(&mut s.baud, b, b.to_string());
                            }
                        });
                });
                ui.end_row();
            }
            kind => {
                let s3 = kind == Kind::S3;
                let l = ui.label(if s3 {
                    "Point d'accès"
                } else {
                    "Hôte distant *"
                });
                ui.horizontal(|ui| {
                    let host = ui
                        .add(
                            TextEdit::singleline(&mut s.host)
                                .hint_text(if s3 {
                                    "Amazon S3"
                                } else {
                                    "serveur.exemple.fr"
                                })
                                .desired_width(210.0),
                        )
                        .labelled_by(l.id);
                    if self.new && ui.memory(|m| m.focused().is_none()) {
                        host.request_focus();
                    }
                    let l = ui.label(if s3 { "Clé d'accès *" } else { "Utilisateur" });
                    ui.add(
                        TextEdit::singleline(&mut s.user)
                            .hint_text(match kind {
                                Kind::Rdp => "DOMAINE\\nom",
                                Kind::Ftp => "anonyme",
                                Kind::Vnc => "pour un Mac",
                                _ => "",
                            })
                            .desired_width(140.0),
                    )
                    .labelled_by(l.id);
                    let l = ui.label("Port");
                    let default = kind.default_port().map_or("auto".into(), |p| p.to_string());
                    ui.add(
                        TextEdit::singleline(&mut self.port)
                            .hint_text(default)
                            .desired_width(50.0),
                    )
                    .labelled_by(l.id);
                });
                ui.end_row();
                if has_password(kind) {
                    let l = ui.label(if s3 { "Clé secrète" } else { "Mot de passe" });
                    ui.horizontal(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut self.password)
                                .password(true)
                                .hint_text(if s.saved_password {
                                    "Enregistré dans le trousseau"
                                } else {
                                    "Facultatif, gardé dans le trousseau"
                                })
                                .desired_width(280.0),
                        )
                        .labelled_by(l.id);
                        if s.saved_password && ui.button("Oublier").clicked() {
                            s.saved_password = false;
                            self.password.clear();
                        }
                    });
                    ui.end_row();
                }
            }
        });
    }

    fn main(&mut self, ui: &mut Ui) {
        let s = &mut self.s;
        let log = |ui: &mut Ui, s: &mut Session| {
            check(ui, &mut s.log, "Enregistrer la sortie dans un journal");
        };
        match s.kind {
            Kind::Ssh => {
                path(ui, "Clé privée", &mut s.key_path, KEY_HINT, false);
                text(ui, "Exécuter la commande", &mut s.command, SHELL_HINT);
                if !s.command.is_empty() {
                    check(ui, &mut s.keep_open, "Ne pas quitter après la commande");
                }
                check(ui, &mut s.compression, "Compression");
                check(
                    ui,
                    &mut s.x11,
                    "Afficher ici les programmes graphiques (X11)",
                );
                check(ui, &mut s.browser, "Navigateur de fichiers SFTP");
                if s.browser {
                    check(ui, &mut s.follow_folder, "Suivre le dossier du terminal");
                }
                log(ui, s);
            }
            Kind::Sftp => {
                path(ui, "Clé privée", &mut s.key_path, KEY_HINT, false);
                check(ui, &mut s.compression, "Compression");
            }
            Kind::Mosh => {
                path(ui, "Clé privée", &mut s.key_path, KEY_HINT, false);
                text(ui, "Exécuter la commande", &mut s.command, SHELL_HINT);
                log(ui, s);
            }
            Kind::Rdp => {
                text(
                    ui,
                    "Résolution",
                    &mut s.resolution,
                    "Adapter à l'onglet, ou 1920x1080",
                );
                if s.resolution.is_empty() {
                    choice(
                        ui,
                        "Zoom",
                        &mut s.zoom,
                        &[
                            (0, "Automatique"),
                            (100, "100 %"),
                            (125, "125 %"),
                            (150, "150 %"),
                            (175, "175 %"),
                            (200, "200 %"),
                            (250, "250 %"),
                            (300, "300 %"),
                        ],
                    );
                }
                choice(
                    ui,
                    "Performances",
                    &mut s.profile,
                    &[
                        (Profile::Auto, "Automatique"),
                        (Profile::Fluid, "Fluidité maximale"),
                        (Profile::Balanced, "Équilibré"),
                        (Profile::Quality, "Haute qualité"),
                        (Profile::Retina, "Retina"),
                        (Profile::Slow, "Connexion lente"),
                        (Profile::Custom, "Personnalisé"),
                    ],
                );
                if s.profile == Profile::Custom {
                    choice(
                        ui,
                        "Couleurs",
                        &mut s.colors,
                        &[
                            (Colors::Full, "Fidèles"),
                            (Colors::Light, "Allégées"),
                            (Colors::Least, "Minimales"),
                        ],
                    );
                    check(ui, &mut s.retina, "Finesse de l'écran (Retina)");
                    check(ui, &mut s.h264, "Vidéo H.264 si le serveur la propose");
                    check(ui, &mut s.effects, "Animations et effets");
                }
                text(ui, "Programme à lancer", &mut s.program, "Bureau complet");
                path(ui, "Dossier partagé", &mut s.drive_folder, "Aucun", true);
                choice(
                    ui,
                    "Son",
                    &mut s.audio,
                    &[
                        (Audio::None, "Aucun son"),
                        (Audio::Local, "Jouer sur cet ordinateur"),
                        (Audio::Remote, "Laisser sur le serveur"),
                    ],
                );
                check(ui, &mut s.clipboard, "Partager le presse-papiers");
                check(ui, &mut s.reconnect, "Reconnexion automatique");
                check(ui, &mut s.admin, "Console d'administration");
                // Les deux profils les plus légers en décident eux-mêmes.
                if !matches!(s.profile, Profile::Fluid | Profile::Slow) {
                    check(ui, &mut s.wallpaper, "Fond d'écran");
                }
                if s.profile != Profile::Slow {
                    check(ui, &mut s.smooth_fonts, "Lissage des polices");
                }
                check(ui, &mut s.nla, "Authentification réseau (NLA)");
                text(
                    ui,
                    "Passerelle RDP",
                    &mut s.gateway,
                    "passerelle.exemple.fr",
                );
                text(
                    ui,
                    "Utilisateur de la passerelle",
                    &mut s.gateway_user,
                    "Le même que pour le serveur",
                );
            }
            Kind::Vnc => {
                check(ui, &mut s.view_only, "Regarder sans agir");
                check(ui, &mut s.clipboard, "Partager le presse-papiers (texte)");
                warning(
                    ui,
                    "VNC ne chiffre ni l'image ni la saisie. Hors d'un réseau de confiance, indiquez une passerelle SSH dans l'onglet Réseau.",
                );
            }
            Kind::Telnet => {
                warning(
                    ui,
                    "Telnet n'est pas chiffré : tout peut être lu en chemin, mots de passe compris. Préférez SSH, ou une passerelle SSH dans l'onglet Réseau.",
                );
                log(ui, s);
            }
            Kind::Ftp => {
                check(ui, &mut s.tls, "Exiger le chiffrement (FTPS explicite)");
                if !s.tls {
                    warning(ui, "Sans chiffrement, le mot de passe circule en clair.");
                }
            }
            Kind::S3 => {
                text(ui, "Région", &mut s.region, "us-east-1");
                check(ui, &mut s.tls, "Connexion chiffrée (HTTPS)");
            }
            Kind::Serial => {
                choice(
                    ui,
                    "Bits de données",
                    &mut s.data_bits,
                    &[(8, "8"), (7, "7")],
                );
                choice(ui, "Bits d'arrêt", &mut s.stop_bits, &[(1, "1"), (2, "2")]);
                choice(
                    ui,
                    "Parité",
                    &mut s.parity,
                    &[
                        (Parity::None, "Aucune"),
                        (Parity::Even, "Paire"),
                        (Parity::Odd, "Impaire"),
                    ],
                );
                choice(
                    ui,
                    "Contrôle de flux",
                    &mut s.flow,
                    &[
                        (Flow::None, "Aucun"),
                        (Flow::Software, "XON/XOFF"),
                        (Flow::Hardware, "RTS/CTS"),
                    ],
                );
                log(ui, s);
            }
            Kind::Shell => log(ui, s),
            Kind::Web => {
                ui.label("La page s'ouvre dans le navigateur du système.");
            }
        }
    }

    fn network(&mut self, ui: &mut Ui) {
        let s = &mut self.s;
        form(ui, "reseau", |ui| {
            text(
                ui,
                "Rebonds SSH",
                &mut s.jump_hosts,
                "utilisateur@passerelle:22,autre@passerelle2",
            );
            if !uses_ssh(s.kind) {
                path(ui, "Clé privée du rebond", &mut s.key_path, KEY_HINT, false);
            }
            choice(
                ui,
                "Proxy",
                &mut s.proxy,
                &[
                    (Proxy::None, "Aucun"),
                    (Proxy::Http, "HTTP"),
                    (Proxy::Socks4, "SOCKS4"),
                    (Proxy::Socks5, "SOCKS5"),
                ],
            );
            if s.proxy != Proxy::None {
                text(ui, "Hôte du proxy", &mut s.proxy_host, "proxy.exemple.fr");
                ui.label("Port du proxy");
                number(ui, &mut s.proxy_port, 65535);
                ui.end_row();
            }
        });
        if !uses_ssh(s.kind) {
            return;
        }
        ui.add_space(8.0);
        ui.strong("Tunnels ouverts à la connexion");
        let mut removed = None;
        for (i, t) in s.tunnels.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                ui.horizontal(|ui| {
                    tunnel_row(ui, t);
                    if ui.button("Retirer").clicked() {
                        removed = Some(i);
                    }
                });
            });
        }
        if let Some(i) = removed {
            s.tunnels.remove(i);
        }
        if ui.button("Ajouter un tunnel").clicked() {
            s.tunnels.push(Tunnel::default());
        }
    }

    fn expert(&mut self, ui: &mut Ui) {
        let s = &mut self.s;
        check(ui, &mut s.agent, "Utiliser l'agent SSH");
        if s.agent {
            check(
                ui,
                &mut s.agent_forwarding,
                "Transmettre l'agent au serveur",
            );
        }
        path(ui, "Certificat", &mut s.certificate_path, "Aucun", false);
        text(ui, "Échange de clés", &mut s.kex, "curve25519-sha256");
        text(ui, "Clés d'hôte", &mut s.host_keys, "ssh-ed25519");
        text(ui, "Chiffrements", &mut s.ciphers, "aes256-gcm@openssh.com");
        ui.label("Maintien de la connexion");
        ui.horizontal(|ui| {
            number(ui, &mut s.keep_alive, 3600);
            ui.label("secondes (0 = non)");
        });
        ui.end_row();
    }

    fn bookmark(&mut self, ui: &mut Ui) {
        let s = &mut self.s;
        let title = s.title().to_string();
        form(ui, "signet", |ui| {
            text(ui, "Nom de la session", &mut s.name, &title);
            text(ui, "Dossier", &mut s.folder, "Production/Web");
            ui.label("Icône");
            ui.horizontal(|ui| {
                art::icon(ui, art::session(s), 24.0);
                if ui.button("Changer…").clicked() {
                    self.icons = !self.icons;
                }
                if !s.icon.is_empty() && ui.button("Icône par défaut").clicked() {
                    s.icon.clear();
                }
            });
            ui.end_row();
        });
        if self.icons {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
                for (name, spec) in art::CHOICES {
                    let (rect, r) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::click());
                    let on = s.icon == spec;
                    crate::view::tile(ui, rect, &r, on, false);
                    art::paint(ui.painter(), rect.shrink(5.0), spec);
                    crate::view::name(&r, name, on);
                    if r.on_hover_text(name).clicked() {
                        s.icon = spec.into();
                        self.icons = false;
                    }
                }
            });
        }
        ui.add_space(6.0);
        form(ui, "signet, suite", |ui| {
            ui.label("Couleur de l'onglet");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut s.color, String::new(), "Aucune");
                for (name, color) in TAB_COLORS {
                    let (rect, r) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                    let on = s.color == name;
                    ui.painter()
                        .circle_filled(rect.center(), if on { 11.0 } else { 8.0 }, color);
                    crate::view::name(&r, name, on);
                    if r.on_hover_text(name).clicked() {
                        s.color = name.into();
                    }
                }
            });
            ui.end_row();
            ui.label("Adresse MAC");
            ui.add(TextEdit::singleline(&mut s.mac).hint_text("00:11:22:33:44:55"))
                .on_hover_text("Pour réveiller la machine par un clic droit sur la session");
            ui.end_row();
            ui.label("Commentaires");
            ui.add(
                TextEdit::multiline(&mut s.comment)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY),
            );
            ui.end_row();
        });
    }
}
