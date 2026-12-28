//! Fenêtre principale : menus, ruban, barre latérale, onglets, volets, accueil.
use crate::{
    app::{Action, App, Layout, Side, shortcuts},
    art,
    keys::{self, Target, label},
    tab::{Status, Tab},
    terminal::Look,
    theme::{ACCENT, TAB_COLORS, tab_color},
};
use coeur::{Session, session::Kind};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, Frame, Key, Margin, Modifiers, Panel,
    Pos2, Rect, Response, RichText, Role, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui,
    UiBuilder, ViewportBuilder, ViewportCommand, ViewportId, WidgetInfo, epaint::TextShape, pos2,
    vec2,
};

const BROADCAST: Color32 = Color32::from_rgb(245, 146, 40);

/// Nom lu par les lecteurs d'écran.
pub fn name(r: &Response, text: &str, selected: bool) {
    r.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, text));
}

/// Fond d'une case cliquable. `filled` : visible même sans survol.
pub fn tile(ui: &Ui, rect: Rect, r: &Response, on: bool, filled: bool) {
    let ink = ui.visuals().strong_text_color();
    let level = if r.is_pointer_button_down_on() {
        0.16
    } else if r.hovered() {
        0.09
    } else if filled {
        0.045
    } else {
        0.0
    };
    let fill = if on {
        ACCENT.gamma_multiply(0.3)
    } else {
        ink.gamma_multiply(level)
    };
    let line = if on {
        ACCENT.gamma_multiply(0.7)
    } else {
        ink.gamma_multiply(if filled { 0.1 } else { 0.0 })
    };
    ui.painter()
        .rect(rect, 9.0, fill, Stroke::new(1.0, line), StrokeKind::Inside);
    if r.has_focus() {
        ui.painter()
            .rect_stroke(rect, 9.0, Stroke::new(2.0, ACCENT), StrokeKind::Inside);
    }
}

pub fn caption(ui: &Ui, center: Pos2, text: &str) {
    ui.painter().text(
        center,
        Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(11.5),
        ui.visuals().text_color(),
    );
}

/// Ligne avec icône, sur toute la largeur.
pub fn row(
    ui: &mut Ui,
    icon: &str,
    text: &str,
    detail: &str,
    indent: f32,
    height: f32,
    on: bool,
) -> Response {
    let (rect, r) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click_and_drag());
    if ui.is_rect_visible(rect) {
        tile(ui, rect, &r, on, false);
        let size = height * 0.72;
        let at = rect.left_center() + vec2(6.0 + indent, 0.0);
        art::paint(
            ui.painter(),
            Rect::from_center_size(at + vec2(size / 2.0, 0.0), vec2(size, size)),
            icon,
        );
        let font = egui::FontId::proportional(13.0);
        let ink = ui.visuals().strong_text_color();
        let p = ui.painter().with_clip_rect(rect.shrink2(vec2(6.0, 0.0)));
        let used = p.text(
            at + vec2(size + 7.0, 0.0),
            Align2::LEFT_CENTER,
            text,
            font,
            ink,
        );
        if !detail.is_empty() {
            let right = rect.with_min_x(used.right() + 12.0).shrink2(vec2(8.0, 0.0));
            p.with_clip_rect(right).text(
                right.right_center(),
                Align2::RIGHT_CENTER,
                detail,
                egui::FontId::proportional(11.0),
                ui.visuals().weak_text_color(),
            );
        }
    }
    name(&r, text, on);
    r
}

/// Place de l'icône dans une entrée de menu.
const GAP: &str = "          ";

/// Entrée de menu avec icône.
fn item(ui: &mut Ui, icon: &str, text: &str, shortcut: &str) -> bool {
    let mut b = egui::Button::new(format!("{GAP}{text}"));
    if !shortcut.is_empty() {
        b = b.shortcut_text(shortcut);
    }
    let r = ui.add(b);
    if !icon.is_empty() {
        let at = r.rect.left_center() + vec2(15.0, 0.0);
        art::paint(
            ui.painter(),
            Rect::from_center_size(at, vec2(17.0, 17.0)),
            icon,
        );
    }
    r.clicked()
}

type ToolEntry = (&'static str, &'static str, Action);

/// Types de session proposés. Mosh n'existe pas sous Windows : seule une session déjà ainsi le garde.
pub fn kinds(current: Kind) -> Vec<Kind> {
    let ok = |k: &Kind| !cfg!(windows) || *k != Kind::Mosh || current == Kind::Mosh;
    Kind::ALL.into_iter().filter(ok).collect()
}

/// Outils de Passerelle.
pub fn own_tools() -> [ToolEntry; 2] {
    [
        ("Générateur de clés SSH", "🔑", Action::Keygen),
        ("Mini-serveurs HTTP et TFTP", "🗄️", Action::Servers),
    ]
}

/// Programmes du système, ouverts dans un terminal.
pub fn system_tools() -> impl Iterator<Item = ToolEntry> {
    let list = systeme::system().tools().iter();
    list.map(|(label, icon, c)| (*label, *icon, Action::Shell((*c).into(), (*label).into())))
}

fn card(ui: &Ui) -> Frame {
    Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .stroke(ui.visuals().window_stroke)
        .corner_radius(12)
}

pub fn matches(s: &Session, text: &str) -> bool {
    let text = text.to_lowercase();
    [&s.name, &s.host, &s.folder, &s.user, &s.comment]
        .iter()
        .any(|v| v.to_lowercase().contains(&text))
}

impl App {
    /// Serveur de l'onglet actif, pour les outils réseau.
    pub fn current_host(&self) -> Option<String> {
        let t = self.tabs.iter().find(|t| Some(t.id) == self.focused)?;
        let host = &t.session.host;
        (t.x11.is_none() && !host.contains('/')).then(|| host.clone())
    }

    pub fn window(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let free = self.dialog.is_none() && self.error.is_none();
        let current = self.tabs.iter().find(|t| Some(t.id) == self.focused);
        keys::prepare(&ctx, target(current.filter(|_| free)));
        if free {
            shortcuts(&ctx, &self.settings.shortcuts, current, &mut self.todo);
        }
        let window = Frame::new().fill(ui.visuals().panel_fill);
        Panel::top("ruban")
            .frame(window)
            .show_separator_line(false)
            .show(ui, |ui| {
                self.menus(ui);
                self.ribbon(ui);
            });
        Panel::left("rail")
            .exact_size(40.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(window)
            .show(ui, |ui| self.rail(ui));
        if self.settings.sidebar {
            Panel::left("lateral")
                .default_size(240.0)
                .size_range(190.0..=520.0)
                .show_separator_line(false)
                .frame(window.inner_margin(Margin {
                    right: 4,
                    bottom: 8,
                    ..Default::default()
                }))
                .show(ui, |ui| {
                    card(ui).show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        self.sidebar(ui);
                    });
                });
        }
        egui::CentralPanel::default()
            .frame(window.inner_margin(Margin {
                left: 4,
                right: 8,
                bottom: 8,
                top: 0,
            }))
            .show(ui, |ui| {
                self.strip(ui);
                card(ui).show(ui, |ui| {
                    self.area = ui.available_size();
                    if self.focused.is_none() || self.panes.is_empty() {
                        self.home(ui);
                    } else {
                        self.panes(ui);
                    }
                    ui.expand_to_include_rect(ui.max_rect());
                });
            });
        self.dropped(&ctx, free);
        self.detached(&ctx);
        self.dialogs(&ctx);
        self.apply(&ctx);
        self.tick(&ctx);
    }

    /// Fichiers glissés depuis le système : envoyés dans le dossier du serveur affiché.
    fn dropped(&mut self, ctx: &egui::Context, free: bool) {
        let (over, paths) = ctx.input(|i| {
            let paths = i.raw.dropped_files.iter().map(|f| f.path().to_path_buf());
            (!i.raw.hovered_files.is_empty(), paths.collect::<Vec<_>>())
        });
        if !free || !over && paths.is_empty() {
            return;
        }
        let visible = self.settings.sidebar && self.side == Side::Files;
        let focused = self.focused;
        let tab = self.tabs.iter().find(|t| Some(t.id) == focused);
        let tab = tab.filter(|t| t.is_dual() || visible);
        let Some((id, files)) = tab.and_then(|t| Some((t.id, t.files.as_ref()?))) else {
            return;
        };
        if !paths.is_empty() {
            let cmd = crate::files::Cmd::Upload(paths);
            return self.todo.push(Action::Files(id, false, cmd));
        }
        let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("dépôt"));
        let (p, rect) = (ctx.layer_painter(layer), ctx.content_rect());
        p.rect_filled(rect, 0.0, Color32::from_black_alpha(150));
        p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            format!("Déposer pour envoyer dans {}", files.remote.path),
            egui::FontId::proportional(20.0),
            Color32::WHITE,
        );
    }

    // MARK: menus et ruban

    fn menus(&mut self, ui: &mut Ui) {
        let height = 32.0;
        let bar = Rect::from_min_size(ui.max_rect().min, vec2(ui.available_width(), height));
        // Zone vide : la glisser déplace la fenêtre, un double clic l'agrandit.
        let handle = ui.interact(bar, ui.scope_id().with("titre"), Sense::click_and_drag());
        if handle.drag_started() {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if handle.double_clicked() {
            let on = ui.input(|i| i.viewport().maximized.unwrap_or(false));
            ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!on));
        }
        ui.add_space(4.0);
        ui.allocate_ui(bar.size() - vec2(0.0, 4.0), |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                // Les boutons de la fenêtre partagent cette ligne, sauf en plein écran.
                let full = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
                let mac = cfg!(target_os = "macos") && !full;
                ui.add_space(if mac { 78.0 } else { 8.0 });
                ui.menu_button("Terminal", |ui| self.terminal_menu(ui));
                ui.menu_button("Sessions", |ui| self.sessions_menu(ui));
                ui.menu_button("Affichage", |ui| self.view_menu(ui));
                ui.menu_button("Outils", |ui| self.tools_menu(ui));
            });
        });
    }

    fn terminal_menu(&mut self, ui: &mut Ui) {
        let todo = &mut self.todo;
        let key = |id: &str| label(&self.settings.shortcuts, id);
        if item(
            ui,
            "#chevron.right noir",
            "Nouveau terminal",
            &key("terminal"),
        ) {
            todo.push(Action::Shell(String::new(), String::new()));
        }
        ui.add_enabled_ui(self.focused.is_some(), |ui| {
            let id = self.focused.unwrap_or_default();
            if item(ui, "", "Dupliquer l'onglet", &key("dupliquer")) {
                todo.push(Action::Copy(id));
            }
            if item(ui, "", "Rechercher dans le terminal…", &key("chercher")) {
                todo.push(Action::Find(id));
            }
            if item(ui, "", "Enregistrer la sortie…", &key("sortie")) {
                todo.push(Action::SaveOutput(id));
            }
            let desktop = self.tabs.iter().find(|t| t.id == id);
            if desktop.is_some_and(|t| t.services.desktop.is_some())
                && item(ui, "", "Envoyer Ctrl+Alt+Suppr", "")
            {
                todo.push(Action::CtrlAltDel(id));
            }
            if item(ui, "", "Fermer l'onglet", &key("fermer")) {
                todo.push(Action::Close(id));
            }
        });
        ui.separator();
        if item(ui, "⚙️", "Réglages…", &key("reglages")) {
            todo.push(Action::Settings);
        }
        if item(ui, "#power rouge", "Quitter", &key("quitter")) {
            todo.push(Action::Quit);
        }
    }

    fn sessions_menu(&mut self, ui: &mut Ui) {
        if item(
            ui,
            "écran bleu+#plus vert",
            "Nouvelle session…",
            &label(&self.settings.shortcuts, "session"),
        ) {
            self.todo.push(Action::New(Kind::Ssh));
        }
        ui.separator();
        let mut list: Vec<_> = self.sessions.iter().collect();
        list.sort_by_key(|s| (s.folder.to_lowercase(), s.title().to_lowercase()));
        ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
            for s in list {
                let label = if s.folder.is_empty() {
                    s.title().to_string()
                } else {
                    format!("{}/{}", s.folder, s.title())
                };
                if item(ui, art::session(s), &label, "") {
                    self.todo.push(Action::OpenIds(vec![s.id.clone()]));
                }
            }
        });
        ui.separator();
        let all = self.sessions.iter().map(|s| s.id.clone()).collect();
        for (label, action) in [
            ("Exporter les sessions…", Action::Export(all)),
            ("Importer des sessions Passerelle…", Action::Import),
            ("Importer ~/.ssh/config", Action::ImportSsh),
            ("Importer des sessions MobaXterm…", Action::ImportMoba),
            ("Revenir à une copie automatique…", Action::Restore),
        ] {
            if item(ui, "", label, "") {
                self.todo.push(action);
            }
        }
    }

    fn view_menu(&mut self, ui: &mut Ui) {
        for (icon, text, key, action) in [
            (
                "#magnifyingglass bleu",
                "Palette de commandes…",
                "palette",
                Action::Palette,
            ),
            ("", "Barre latérale", "lateral", Action::Sidebar),
            ("", "Agrandir le texte", "agrandir", Action::Zoom(1.0)),
            ("", "Réduire le texte", "reduire", Action::Zoom(-1.0)),
            ("", "Basculer thème clair / sombre", "", Action::ToggleTheme),
            ("", "Plein écran", "", Action::FullScreen),
            ("", "Statistiques du bureau à distance", "", Action::Stats),
        ] {
            if item(ui, icon, text, &label(&self.settings.shortcuts, key)) {
                self.todo.push(action);
            }
        }
        ui.separator();
        self.split_menu(ui);
    }

    fn split_menu(&mut self, ui: &mut Ui) {
        for ((layout, text, icon), id) in Layout::ALL
            .into_iter()
            .zip(["un", "colonnes", "lignes", "grille"])
        {
            if item(ui, icon, text, &label(&self.settings.shortcuts, id)) {
                self.todo.push(Action::Split(layout));
            }
        }
    }

    fn tools_menu(&mut self, ui: &mut Ui) {
        if item(ui, "🚇", "Tunnels SSH…", "") {
            self.todo.push(Action::Tunnels);
        }
        if item(ui, "📡", "Outils réseau…", "") {
            let host = self.current_host();
            self.todo.push(Action::Network(host));
        }
        let icon = "#macwindow.on.rectangle bleu";
        if item(ui, icon, "Programmes graphiques distants (X11)", "") {
            self.todo.push(Action::X11);
        }
        ui.separator();
        let label = if self.broadcast {
            "Quitter MultiExec"
        } else {
            "MultiExec : écrire partout à la fois"
        };
        if item(ui, "#square.split.2x2.fill orange", label, "") {
            self.todo.push(Action::Broadcast(!self.broadcast));
        }
        if item(ui, "🎬", self.record_label(), "") {
            self.todo.push(Action::Record);
        }
        ui.separator();
        for (label, icon, action) in own_tools().into_iter().chain(system_tools()) {
            if item(ui, icon, label, "") {
                self.todo.push(action);
            }
        }
    }

    fn record_label(&self) -> &'static str {
        if self.recording.is_some() {
            "Terminer la macro"
        } else {
            "Enregistrer une macro"
        }
    }

    /// Macros : enregistrer, rejouer, modifier.
    fn macro_panel(&mut self, ui: &mut Ui) {
        if ui.button(self.record_label()).clicked() {
            self.todo.push(Action::Record);
        }
        if self.recording.is_some() {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "Tout ce que vous tapez dans ce terminal est enregistré, mots de passe compris.",
            );
        }
        ui.add_space(4.0);
        if self.macros.is_empty() {
            ui.label("Une macro retient ce que vous tapez dans un terminal, pour le rejouer d'un double clic.");
        }
        for m in &self.macros {
            let r = row(ui, "🎬", &m.name, "", 0.0, 26.0, false);
            if r.double_clicked() {
                self.todo.push(Action::Play(m.id.clone()));
            }
            r.context_menu(|ui| {
                for (label, action) in [
                    ("Exécuter", Action::Play(m.id.clone())),
                    ("Modifier…", Action::EditMacro(m.id.clone())),
                    ("Supprimer", Action::DeleteMacro(m.id.clone())),
                ] {
                    if ui.button(label).clicked() {
                        self.todo.push(action);
                    }
                }
            });
        }
    }

    fn ribbon(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.add_space(8.0);
            if big(ui, "écran bleu+#plus vert", "Session").clicked() {
                self.todo.push(Action::New(Kind::Ssh));
            }
            let r = big(ui, "⭐", "Sessions");
            egui::Popup::menu(&r).show(|ui| self.sessions_menu(ui));
            let r = big(ui, "🧰", "Outils");
            egui::Popup::menu(&r).show(|ui| self.tools_menu(ui));
            if big(ui, "🚇", "Tunnels").clicked() {
                self.todo.push(Action::Tunnels);
            }
            if big(ui, "📡", "Réseau").clicked() {
                let host = self.current_host();
                self.todo.push(Action::Network(host));
            }
            if big(ui, "#square.split.2x2.fill orange", "MultiExec").clicked() {
                self.todo.push(Action::Broadcast(!self.broadcast));
            }
            ui.separator();
            let r = big(ui, "🔎", "Affichage");
            egui::Popup::menu(&r).show(|ui| self.view_menu(ui));
            let r = big(ui, "#square.split.2x2.fill violet", "Diviser");
            egui::Popup::menu(&r).show(|ui| self.split_menu(ui));
            if big(ui, "#magnifyingglass bleu", "Rechercher").clicked() {
                self.todo.push(Action::Palette);
            }
            ui.separator();
            if big(ui, "⚙️", "Réglages").clicked() {
                self.todo.push(Action::Settings);
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(8.0);
                if big(ui, "#power rouge", "Quitter").clicked() {
                    self.todo.push(Action::Quit);
                }
            });
        });
        ui.add_space(4.0);
    }

    // MARK: barre latérale

    fn rail(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 3.0;
        let open = self.settings.sidebar;
        let (rect, r) = ui.allocate_exact_size(vec2(32.0, 26.0), Sense::click());
        tile(ui, rect, &r, false, false);
        let ink = ui.visuals().weak_text_color();
        let mark = Rect::from_center_size(rect.center(), vec2(11.0, 11.0));
        art::symbol(
            ui.painter(),
            mark,
            if open {
                "chevron.left"
            } else {
                "chevron.right"
            },
            ink,
        );
        name(&r, "Barre latérale", open);
        if r.on_hover_text("Afficher ou masquer la barre latérale")
            .clicked()
        {
            self.todo.push(Action::Sidebar);
        }
        for (side, label, icon) in [
            (Side::Sessions, "Sessions", "⭐"),
            (Side::Files, "Fichiers", "dossier+🌐"),
            (Side::Tools, "Outils", "🧰"),
            (Side::Macros, "Macros", "🎬"),
        ] {
            let on = open && self.side == side;
            let (rect, r) = ui.allocate_exact_size(vec2(32.0, 92.0), Sense::click());
            tile(ui, rect, &r, on, false);
            art::paint(
                ui.painter(),
                Rect::from_center_size(rect.center_top() + vec2(0.0, 17.0), vec2(18.0, 18.0)),
                icon,
            );
            let ink = ui.visuals().text_color();
            let galley =
                ui.painter()
                    .layout_no_wrap(label.into(), egui::FontId::proportional(12.0), ink);
            // Texte de bas en haut : il tourne autour de son coin.
            let size = galley.size();
            let at = pos2(rect.center().x - size.y / 2.0, rect.top() + 32.0 + size.x);
            ui.painter()
                .add(TextShape::new(at, galley, ink).with_angle(-std::f32::consts::FRAC_PI_2));
            name(&r, label, on);
            if r.clicked() {
                if on {
                    self.todo.push(Action::Sidebar);
                } else {
                    self.side = side;
                    self.settings.sidebar = true;
                }
            }
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let inner = Frame::new().inner_margin(8);
        inner.show(ui, |ui| {
            let r = ui.add(
                TextEdit::singleline(&mut self.quick)
                    .hint_text("⚡ Connexion rapide…")
                    .desired_width(f32::INFINITY),
            );
            let r = r.on_hover_text("utilisateur@hôte:port");
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !self.quick.is_empty() {
                self.todo
                    .push(Action::Quick(std::mem::take(&mut self.quick)));
            }
            ui.add_space(2.0);
            match self.side {
                Side::Files => {
                    let focused = self.focused;
                    let tab = self.tabs.iter_mut().find(|t| Some(t.id) == focused);
                    match tab {
                        Some(t) if t.is_dual() => {
                            ui.label("Cet onglet affiche déjà ses fichiers.");
                        }
                        Some(Tab {
                            files: Some(files),
                            id,
                            follow,
                            ..
                        }) => files.single(ui, *id, follow, &mut self.todo),
                        _ => {
                            ui.label("Les fichiers du serveur s'affichent ici quand l'onglet actif est une session SSH.");
                        }
                    }
                }
                Side::Tools => {
                    let network = ("Outils réseau", "📡", Action::Network(self.current_host()));
                    let list = [network].into_iter().chain(own_tools());
                    for (label, icon, action) in list.chain(system_tools()) {
                        if row(ui, icon, label, "", 0.0, 26.0, false).clicked() {
                            self.todo.push(action);
                        }
                    }
                }
                Side::Macros => self.macro_panel(ui),
                Side::Sessions => {
                    let height = ui.available_height() - 34.0;
                    ScrollArea::vertical()
                        .auto_shrink(false)
                        .max_height(height)
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            self.tree(ui);
                        });
                    ui.add(
                        TextEdit::singleline(&mut self.filter)
                            .hint_text("Filtrer les sessions")
                            .desired_width(f32::INFINITY),
                    );
                }
            }
        });
    }

    fn tree(&mut self, ui: &mut Ui) {
        let mut shown: Vec<Session> = self
            .sessions
            .iter()
            .filter(|s| self.filter.is_empty() || matches(s, &self.filter))
            .cloned()
            .collect();
        shown.sort_by_key(|s| s.title().to_lowercase());
        self.folder(ui, &shown, "", "Sessions utilisateur", 0);
        let rest = ui.available_rect_before_wrap();
        let r = ui.interact(rest, ui.scope_id().with("vide"), Sense::click());
        if r.clicked() {
            self.selected.clear();
        }
        r.context_menu(|ui| {
            if item(ui, "écran bleu+#plus vert", "Nouvelle session…", "") {
                self.todo.push(Action::New(Kind::Ssh));
            }
            if item(ui, "dossier", "Nouveau dossier…", "") {
                self.todo.push(Action::NewFolder(Vec::new(), String::new()));
            }
        });
    }

    fn folder(&mut self, ui: &mut Ui, all: &[Session], path: &str, label: &str, depth: usize) {
        let indent = depth as f32 * 14.0;
        let id = ui.make_persistent_id(("dossier", path));
        let mut open = ui.data_mut(|d| *d.get_persisted_mut_or(id, true));
        let icon = if path.is_empty() {
            "dossier+⭐"
        } else {
            "dossier"
        };
        let r = row(
            ui,
            icon,
            label,
            if open { "" } else { "…" },
            indent,
            25.0,
            false,
        );
        if r.clicked() {
            open = !open;
            ui.data_mut(|d| d.insert_persisted(id, open));
        }
        r.context_menu(|ui| {
            if item(ui, "dossier", "Nouveau dossier…", "") {
                ui.data_mut(|d| d.insert_persisted(id, true));
                self.todo.push(Action::NewFolder(Vec::new(), path.into()));
            }
            let inside = format!("{path}/");
            let used = |s: &Session| s.folder == path || s.folder.starts_with(&inside);
            if !path.is_empty() && !self.sessions.iter().any(used) {
                ui.separator();
                if item(ui, "", "Supprimer le dossier vide", "") {
                    self.todo.push(Action::RemoveFolder(path.into()));
                }
            }
        });
        if r.dnd_hover_payload::<String>().is_some() {
            ui.painter()
                .rect_stroke(r.rect, 7.0, Stroke::new(2.0, ACCENT), StrokeKind::Inside);
        }
        if let Some(dragged) = r.dnd_release_payload::<String>() {
            // Une session prise dans la sélection emmène toute la sélection.
            let ids = if self.selected.contains(&*dragged) {
                self.selected.iter().cloned().collect()
            } else {
                vec![(*dragged).clone()]
            };
            self.todo.push(Action::MoveTo(ids, path.into()));
        }
        if !open {
            return;
        }
        let prefix = if path.is_empty() {
            String::new()
        } else {
            format!("{path}/")
        };
        // Une recherche ne montre que les dossiers où elle a trouvé quelque chose.
        let empty = self.settings.folders.iter();
        let empty = empty.filter(|_| self.filter.is_empty());
        let mut inside: Vec<String> = all
            .iter()
            .map(|s| &s.folder)
            .chain(empty)
            .filter(|f| *f != path)
            .filter_map(|f| f.strip_prefix(&prefix)?.split('/').next())
            .filter(|n| !n.is_empty())
            .map(String::from)
            .collect();
        inside.sort_by_key(|n| n.to_lowercase());
        inside.dedup();
        for n in inside {
            self.folder(ui, all, &format!("{prefix}{n}"), &n, depth + 1);
        }
        for s in all.iter().filter(|s| s.folder == path) {
            self.leaf(ui, s, indent + 14.0);
        }
    }

    fn leaf(&mut self, ui: &mut Ui, s: &Session, indent: f32) {
        let on = self.selected.contains(&s.id);
        let r = row(ui, art::session(s), s.title(), "", indent, 25.0, on);
        if let Some(c) = tab_color(&s.color) {
            ui.painter()
                .circle_filled(r.rect.right_center() - vec2(12.0, 0.0), 4.0, c);
        }
        r.dnd_set_drag_payload(s.id.clone());
        if r.clicked() {
            if ui.input(|i| i.modifiers.command) {
                if !self.selected.remove(&s.id) {
                    self.selected.insert(s.id.clone());
                }
            } else {
                self.selected = [s.id.clone()].into();
            }
        }
        if r.secondary_clicked() && !on {
            self.selected = [s.id.clone()].into();
        }
        if r.double_clicked() {
            self.todo.push(Action::OpenIds(vec![s.id.clone()]));
        }
        r.context_menu(|ui| self.session_menu(ui, s));
        let about = [&*s.host, &s.comment].map(str::trim).join("\n");
        if !about.trim().is_empty() {
            r.on_hover_text(about.trim());
        }
    }

    fn session_menu(&mut self, ui: &mut Ui, s: &Session) {
        let ids: Vec<String> = self.selected.iter().cloned().collect();
        let todo = &mut self.todo;
        let many = ids.len() > 1;
        if many {
            if item(ui, "", &format!("Ouvrir les {} sessions", ids.len()), "") {
                todo.push(Action::OpenIds(ids.clone()));
            }
        } else {
            if item(ui, "#chevron.right vert", "Exécuter", "") {
                todo.push(Action::OpenIds(vec![s.id.clone()]));
            }
            if item(ui, "", "Modifier la session…", "") {
                todo.push(Action::Edit(s.id.clone()));
            }
            if item(ui, "", "Dupliquer la session", "") {
                todo.push(Action::DuplicateSession(s.id.clone()));
            }
            if !s.mac.trim().is_empty() && item(ui, "", "Réveiller la machine", "") {
                todo.push(Action::Wake(s.mac.clone()));
            }
        }
        ui.menu_button(format!("{GAP}Déplacer vers"), |ui| {
            if ui.button("Sessions utilisateur").clicked() {
                todo.push(Action::MoveTo(ids.clone(), String::new()));
            }
            let folders: std::collections::BTreeSet<_> = self
                .sessions
                .iter()
                .map(|s| &s.folder)
                .chain(&self.settings.folders)
                .collect();
            for f in folders.into_iter().filter(|f| !f.is_empty()) {
                if ui.button(f).clicked() {
                    todo.push(Action::MoveTo(ids.clone(), f.clone()));
                }
            }
            ui.separator();
            if ui.button("Nouveau dossier…").clicked() {
                todo.push(Action::NewFolder(ids.clone(), String::new()));
            }
        });
        if item(ui, "", "Exporter…", "") {
            todo.push(Action::Export(ids.clone()));
        }
        ui.separator();
        if item(ui, "", "Supprimer…", "") {
            todo.push(Action::Delete(ids));
        }
    }

    // MARK: onglets

    fn strip(&mut self, ui: &mut Ui) {
        ScrollArea::horizontal()
            .id_salt("onglets")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_height(34.0);
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let (rect, r) = ui.allocate_exact_size(vec2(36.0, 28.0), Sense::click());
                    tile(ui, rect, &r, self.focused.is_none(), true);
                    art::paint(
                        ui.painter(),
                        Rect::from_center_size(rect.center(), vec2(18.0, 18.0)),
                        "🏠",
                    );
                    name(&r, "Accueil", self.focused.is_none());
                    if r.on_hover_text("Accueil").clicked() {
                        self.todo.push(Action::Home);
                    }
                    let mut spots = Vec::new();
                    let mut dragged = None;
                    let mut number = 0;
                    for (i, t) in self.tabs.iter().enumerate() {
                        if t.detached {
                            continue;
                        }
                        number += 1;
                        // Identifié par l'onglet, pas par sa place, qui change pendant le glissement.
                        let r = ui
                            .push_id(t.id, |ui| {
                                tab(ui, t, number, self.focused == Some(t.id), &mut self.todo)
                            })
                            .inner;
                        if r.dragged() {
                            dragged = Some((t.id, i, r.rect));
                        }
                        spots.push((i, r.rect));
                    }
                    // Milieu dépassé : sans cela, un onglet large et un étroit s'échangeraient sans fin.
                    if let (Some((id, from, mine)), Some(p)) =
                        (dragged, ui.input(|i| i.pointer.interact_pos()))
                    {
                        let over = spots.iter().find(|(i, r)| {
                            *i != from
                                && r.x_range().contains(p.x)
                                && if r.center().x > mine.center().x {
                                    p.x > r.center().x
                                } else {
                                    p.x < r.center().x
                                }
                        });
                        if let Some((to, _)) = over {
                            self.todo.push(Action::MoveTab(id, *to));
                        }
                    }
                    let (rect, r) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
                    tile(ui, rect, &r, false, false);
                    art::symbol(
                        ui.painter(),
                        Rect::from_center_size(rect.center(), vec2(12.0, 12.0)),
                        "plus",
                        ui.visuals().text_color(),
                    );
                    name(&r, "Nouveau terminal", false);
                    if r.on_hover_text("Nouveau terminal").clicked() {
                        self.todo.push(Action::Shell(String::new(), String::new()));
                    }
                });
            });
    }

    // MARK: volets

    fn panes(&mut self, ui: &mut Ui) {
        let look = self.look(ui.ctx());
        let free = self.dialog.is_none() && self.error.is_none();
        let mut area = ui.max_rect().shrink(1.0);
        if self.broadcast {
            let bar = area.with_max_y(area.top() + 30.0);
            area.set_top(bar.bottom());
            ui.painter()
                .rect_filled(bar, 9.0, BROADCAST.gamma_multiply(0.25));
            let n = self.focused.map_or(0, |f| self.targets(f).len());
            let text = format!("MultiExec : la saisie part vers {n} terminaux");
            let mut child = ui.new_child(
                UiBuilder::new()
                    .max_rect(bar.shrink2(vec2(10.0, 3.0)))
                    .layout(egui::Layout::left_to_right(Align::Center)),
            );
            child.strong(text);
            if child.button("Quitter MultiExec").clicked() {
                self.todo.push(Action::Broadcast(false));
            }
        }
        let ids = self.panes.clone();
        let gap = 6.0;
        let cut = |r: Rect, at: f32, across: bool| {
            if across {
                let x = r.left() + (r.width() - gap) * at;
                (r.with_max_x(x), r.with_min_x(x + gap))
            } else {
                let y = r.top() + (r.height() - gap) * at;
                (r.with_max_y(y), r.with_min_y(y + gap))
            }
        };
        let [x, y] = self.split;
        let rects: Vec<Rect> = match (ids.len(), self.layout) {
            (0 | 1, _) => vec![area],
            (2, Layout::Rows) => {
                let (a, b) = cut(area, y, false);
                vec![a, b]
            }
            (2, _) => {
                let (a, b) = cut(area, x, true);
                vec![a, b]
            }
            (n, _) => {
                let (top, bottom) = cut(area, y, false);
                let (a, b) = cut(top, x, true);
                if n == 3 {
                    vec![a, b, bottom]
                } else {
                    let (c, d) = cut(bottom, x, true);
                    vec![a, b, c, d]
                }
            }
        };
        for (id, rect) in ids.iter().zip(&rects) {
            let active = free && self.focused == Some(*id);
            let Some(t) = self.tabs.iter_mut().find(|t| t.id == *id) else {
                continue;
            };
            let mut child = ui.new_child(UiBuilder::new().id_salt(id).max_rect(*rect));
            child.set_clip_rect(rect.intersect(ui.clip_rect()));
            pane(&mut child, t, &look, active, ids.len() > 1, &mut self.todo);
            let line = match self.broadcast && t.is_terminal() {
                true => Some(BROADCAST),
                false => (ids.len() > 1 && self.focused == Some(*id)).then_some(ACCENT),
            };
            if let Some(c) = line {
                ui.painter()
                    .rect_stroke(*rect, 6.0, Stroke::new(2.0, c), StrokeKind::Inside);
            }
        }
        // Séparateurs, à glisser.
        let across = ids.len() > 2 || ids.len() == 2 && self.layout != Layout::Rows;
        let down = ids.len() > 2 || ids.len() == 2 && self.layout == Layout::Rows;
        if across {
            let bottom = if ids.len() == 3 {
                rects[0].bottom()
            } else {
                area.bottom()
            };
            let line = Rect::from_min_max(
                pos2(rects[0].right(), area.top()),
                pos2(rects[1].left(), bottom),
            );
            let r = ui
                .interact(line, ui.scope_id().with("colonnes"), Sense::drag())
                .on_hover_and_drag_cursor(CursorIcon::ResizeHorizontal);
            self.split[0] = (x + r.drag_delta().x / area.width()).clamp(0.15, 0.85);
        }
        if down {
            let below = rects[ids.len() - 1];
            let line = Rect::from_min_max(
                pos2(area.left(), rects[0].bottom()),
                pos2(area.right(), below.top()),
            );
            let r = ui
                .interact(line, ui.scope_id().with("lignes"), Sense::drag())
                .on_hover_and_drag_cursor(CursorIcon::ResizeVertical);
            self.split[1] = (y + r.drag_delta().y / area.height()).clamp(0.15, 0.85);
        }
    }

    /// Onglets détachés, chacun dans sa fenêtre. La fermer ramène l'onglet dans la principale.
    fn detached(&mut self, ctx: &egui::Context) {
        let look = self.look(ctx);
        let free = self.dialog.is_none() && self.error.is_none();
        for t in self.tabs.iter_mut().filter(|t| t.detached) {
            let id = t.id;
            let builder = ViewportBuilder::default()
                .with_title(t.title())
                .with_app_id("passerelle")
                .with_inner_size([900.0, 600.0])
                .with_min_inner_size([400.0, 260.0]);
            let todo = &mut self.todo;
            ctx.show_viewport_immediate(
                ViewportId::from_hash_of(("onglet", id)),
                builder,
                |ui, _| {
                    keys::prepare(ui.ctx(), target(free.then_some(&*t)));
                    if free {
                        shortcuts(ui.ctx(), &self.settings.shortcuts, Some(t), todo);
                    }
                    ui.painter()
                        .rect_filled(ui.max_rect(), 0.0, ui.visuals().panel_fill);
                    pane(ui, t, &look, free, false, todo);
                    if ui.input(|i| i.viewport().close_requested()) {
                        todo.push(Action::Detach(id, false));
                    }
                },
            );
        }
    }

    // MARK: accueil

    fn home(&mut self, ui: &mut Ui) {
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(26.0);
                let logo = self.logo.get_or_insert_with(|| {
                    let i = crate::icon();
                    let size = [i.width as usize, i.height as usize];
                    ui.ctx().load_texture(
                        "icône",
                        egui::ColorImage::from_rgba_unmultiplied(size, &i.rgba),
                        egui::TextureOptions::LINEAR,
                    )
                });
                ui.add(egui::Image::new((logo.id(), vec2(92.0, 92.0))));
                ui.label(RichText::new("Passerelle").size(34.0).strong());
                ui.add_space(12.0);
                let recover: Vec<String> = self
                    .previous
                    .iter()
                    .filter(|id| self.session(id).is_some())
                    .cloned()
                    .collect();
                if ui.button("Démarrer un terminal local").clicked() {
                    self.todo.push(Action::Shell(String::new(), String::new()));
                }
                if self.tabs.is_empty()
                    && !recover.is_empty()
                    && ui.button("♻️ Rouvrir les sessions précédentes").clicked()
                {
                    self.todo.push(Action::OpenIds(recover));
                }
                ui.add_space(10.0);
                let shown: Vec<Session> = if self.search.is_empty() {
                    self.settings
                        .recent
                        .iter()
                        .filter_map(|id| self.session(id))
                        .cloned()
                        .collect()
                } else {
                    let found = self.sessions.iter().filter(|s| matches(s, &self.search));
                    found.take(9).cloned().collect()
                };
                let r = ui.add(
                    TextEdit::singleline(&mut self.search)
                        .hint_text("🔎 Rechercher une session ou saisir un serveur…")
                        .font(egui::FontId::proportional(15.0))
                        .desired_width(500.0),
                );
                if r.lost_focus()
                    && ui.input(|i| i.key_pressed(Key::Enter))
                    && !self.search.is_empty()
                {
                    self.todo.push(match shown.first() {
                        Some(s) => Action::OpenIds(vec![s.id.clone()]),
                        None => Action::Quick(self.search.clone()),
                    });
                    self.search.clear();
                }
                ui.add_space(14.0);
                self.kinds(ui);
                ui.add_space(14.0);
                if !shown.is_empty() {
                    ui.strong(if self.search.is_empty() {
                        "Sessions récentes"
                    } else {
                        "Résultats"
                    });
                }
                for line in shown.chunks(3) {
                    centered(ui, 3, 196.0, 36.0, |ui, i| {
                        if let Some(s) = line.get(i) {
                            let r = row(ui, art::session(s), s.title(), "", 2.0, 36.0, false);
                            ui.painter().rect_stroke(
                                r.rect,
                                9.0,
                                ui.visuals().window_stroke,
                                StrokeKind::Inside,
                            );
                            if r.on_hover_text(&s.host).clicked() {
                                self.todo.push(Action::OpenIds(vec![s.id.clone()]));
                            }
                        }
                    });
                }
                ui.add_space(20.0);
            });
        });
    }

    /// Grille des types de session.
    fn kinds(&mut self, ui: &mut Ui) {
        for line in kinds(Kind::Ssh).chunks(6) {
            self.kind_line(ui, line);
        }
    }

    fn kind_line(&mut self, ui: &mut Ui, kinds: &[Kind]) {
        centered(ui, kinds.len(), 84.0, 80.0, |ui, i| {
            let k = kinds[i];
            let (rect, r) = ui.allocate_exact_size(vec2(84.0, 80.0), Sense::click());
            tile(ui, rect, &r, false, true);
            art::paint(
                ui.painter(),
                Rect::from_center_size(rect.center_top() + vec2(0.0, 32.0), vec2(40.0, 40.0)),
                art::kind(k),
            );
            caption(ui, rect.center_bottom() - vec2(0.0, 13.0), k.label());
            name(&r, k.label(), false);
            if r.on_hover_text(format!("Nouvelle session {}", k.label()))
                .clicked()
            {
                self.todo.push(Action::New(k));
            }
        });
    }
}

/// `n` cases de même taille, centrées.
fn centered(ui: &mut Ui, n: usize, width: f32, height: f32, mut show: impl FnMut(&mut Ui, usize)) {
    let gap = 8.0;
    let total = n as f32 * (width + gap) - gap;
    let (rect, _) = ui.allocate_exact_size(vec2(total, height), Sense::hover());
    for i in 0..n {
        let min = rect.min + vec2(i as f32 * (width + gap), 0.0);
        let cell = Rect::from_min_size(min, vec2(width, height));
        show(
            &mut ui.new_child(UiBuilder::new().id_salt(i).max_rect(cell)),
            i,
        );
    }
    ui.add_space(2.0);
}

/// Grand bouton du ruban.
fn big(ui: &mut Ui, icon: &str, text: &str) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(66.0, 56.0), Sense::click());
    tile(ui, rect, &r, false, false);
    art::paint(
        ui.painter(),
        Rect::from_center_size(rect.center_top() + vec2(0.0, 22.0), vec2(31.0, 31.0)),
        icon,
    );
    caption(ui, rect.center_bottom() - vec2(0.0, 9.0), text);
    name(&r, text, false);
    r
}

fn tab(ui: &mut Ui, t: &Tab, number: usize, on: bool, todo: &mut Vec<Action>) -> Response {
    let font = egui::FontId::proportional(12.5);
    let ink = if on {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().text_color()
    };
    let mut job =
        egui::text::LayoutJob::simple_singleline(format!("{number}. {}", t.title()), font, ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(190.0);
    let galley = ui.painter().layout_job(job);
    let (rect, r) =
        ui.allocate_exact_size(vec2(galley.size().x + 60.0, 28.0), Sense::click_and_drag());
    let tint = tab_color(&t.color);
    let fill = match (on, tint) {
        (true, None) => ui.visuals().extreme_bg_color,
        (true, Some(c)) => ui.visuals().extreme_bg_color.lerp_to_gamma(c, 0.4),
        (false, Some(c)) => c.gamma_multiply(0.25),
        (false, None) => ink.gamma_multiply(if r.hovered() { 0.12 } else { 0.06 }),
    };
    let line = if on {
        tint.unwrap_or(ACCENT)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter()
        .rect(rect, 9.0, fill, Stroke::new(1.5, line), StrokeKind::Inside);
    let icon = Rect::from_center_size(rect.left_center() + vec2(17.0, 0.0), vec2(17.0, 17.0));
    art::paint(ui.painter(), icon, art::session(&t.session));
    let light = match t.status() {
        Status::Running => None,
        Status::Connecting => Some(Color32::from_rgb(240, 180, 40)),
        Status::Ended(_) => Some(Color32::from_rgb(230, 80, 70)),
    };
    if let Some(c) = light {
        ui.painter()
            .circle_filled(icon.right_bottom() - vec2(1.0, 2.0), 4.0, c);
    }
    let at = pos2(rect.left() + 30.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, ink);
    let cross = Rect::from_center_size(rect.right_center() - vec2(14.0, 0.0), vec2(18.0, 18.0));
    let c = ui.interact(cross, r.id.with("fermer"), Sense::click());
    tile(ui, cross, &c, false, false);
    art::symbol(
        ui.painter(),
        cross.shrink(5.5),
        "xmark",
        ui.visuals().weak_text_color(),
    );
    name(&c, &format!("Fermer {}", t.title()), false);
    name(&r, t.title(), on);
    let id = t.id;
    if c.clicked() || r.middle_clicked() {
        todo.push(Action::Close(id));
    } else if r.clicked() || r.drag_started() {
        todo.push(Action::Show(id));
    }
    r.context_menu(|ui| {
        if t.services.desktop.is_some() && ui.button("Envoyer Ctrl+Alt+Suppr").clicked() {
            todo.push(Action::CtrlAltDel(id));
        }
        for (label, action) in [
            ("Renommer l'onglet…", Action::RenameTab(id)),
            ("Dupliquer l'onglet", Action::Copy(id)),
            ("Détacher l'onglet", Action::Detach(id, true)),
            ("Enregistrer la sortie…", Action::SaveOutput(id)),
        ] {
            if ui.button(label).clicked() {
                todo.push(action);
            }
        }
        ui.menu_button("Couleur de l'onglet", |ui| {
            if ui.button("Aucune").clicked() {
                todo.push(Action::Color(id, String::new()));
            }
            for (label, c) in TAB_COLORS {
                if ui.button(RichText::new(label).color(c)).clicked() {
                    todo.push(Action::Color(id, label.into()));
                }
            }
        });
        ui.separator();
        if ui.button("Fermer l'onglet").clicked() {
            todo.push(Action::Close(id));
        }
        if ui.button("Fermer les autres onglets").clicked() {
            todo.push(Action::CloseOthers(id));
        }
    });
    r
}

/// Un onglet : recherche, terminal, état, question en attente.
fn pane(ui: &mut Ui, t: &mut Tab, look: &Look, active: bool, titled: bool, todo: &mut Vec<Action>) {
    let id = t.id;
    let whole = ui.max_rect();
    ui.spacing_mut().item_spacing.y = 0.0;
    if t.find.is_some() {
        find_bar(ui, t);
    }
    let ended = matches!(t.status(), Status::Ended(_));
    let mut rest = ui.available_rect_before_wrap();
    if titled {
        let bar = rest.with_min_y(rest.bottom() - 22.0);
        rest.set_bottom(bar.top());
        let tint = tab_color(&t.color).unwrap_or(ui.visuals().strong_text_color());
        ui.painter().rect_filled(
            bar,
            0.0,
            tint.gamma_multiply(if active { 0.22 } else { 0.1 }),
        );
        caption(ui, bar.center(), t.title());
        if ui
            .interact(bar, ui.scope_id().with("titre"), Sense::click())
            .clicked()
        {
            todo.push(Action::Focus(id));
        }
    }
    if ended {
        let bar = rest.with_min_y(rest.bottom() - 36.0);
        rest.set_bottom(bar.top());
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(bar.shrink2(vec2(10.0, 4.0)))
                .layout(egui::Layout::right_to_left(Align::Center)),
        );
        if child.button("Reconnecter").clicked() {
            todo.push(Action::Reconnect(id));
        }
        if child.button("Fermer").clicked() {
            todo.push(Action::Close(id));
        }
        child.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
            match t.status() {
                Status::Ended(connexions::End::Lost(why)) if t.is_dual() => ui.label(why),
                _ if t.has_work() => ui.label("Session terminée, transferts ou renvois en cours"),
                _ => ui.label("Session terminée"),
            }
        });
    }
    if t.is_dual()
        && let Some(files) = &mut t.files
    {
        let title = t.renamed.as_deref().unwrap_or(t.session.title());
        let title = format!("{} : {title}", t.session.kind.label());
        let rect = rest.shrink(6.0);
        let mut child = ui.new_child(UiBuilder::new().id_salt("fichiers").max_rect(rect));
        files.dual(&mut child, id, &title, todo);
        if !active && ui.rect_contains_pointer(rest) && ui.input(|i| i.pointer.any_pressed()) {
            todo.push(Action::Focus(id));
        }
        return question(ui, t, whole, active);
    }
    t.area = rest.size();
    let asking = t.question(|_| ()).is_some() || t.terminal.paste.is_some();
    if let Some(desktop) = t.services.desktop.clone().filter(|_| !ended) {
        let mut child = ui.new_child(UiBuilder::new().id_salt("bureau").max_rect(rest));
        child.set_clip_rect(rest.intersect(ui.clip_rect()));
        let r = t
            .view
            .ui(&mut child, &*desktop, active && !asking, look.stats);
        if r.is_pointer_button_down_on() && !active {
            todo.push(Action::Focus(id));
        }
        return question(ui, t, whole, active);
    }
    let mut child = ui.new_child(UiBuilder::new().id_salt("terminal").max_rect(rest));
    child.set_clip_rect(rest.intersect(ui.clip_rect()));
    let r = t.terminal.ui(&mut child, look, active && !asking);
    if r.is_pointer_button_down_on() && !active {
        todo.push(Action::Focus(id));
    }
    if !t.terminal.owns_mouse() || ui.input(|i| i.modifiers.shift) || r.context_menu_opened() {
        r.context_menu(|ui| {
            let selected = t.terminal.has_selection();
            if ui
                .add_enabled(selected, egui::Button::new("Copier"))
                .clicked()
            {
                t.terminal.copy();
            }
            if ui.button("Coller").clicked() {
                ui.ctx().send_viewport_cmd(ViewportCommand::RequestPaste);
            }
            if ui.button("Tout sélectionner").clicked() {
                t.terminal.select_all();
            }
            ui.separator();
            if ui.button("Rechercher…").clicked() {
                todo.push(Action::Focus(id));
                todo.push(Action::Find(id));
            }
            if ui.button("Enregistrer la sortie…").clicked() {
                todo.push(Action::SaveOutput(id));
            }
            if ui.button("Réinitialiser le terminal").clicked() {
                t.terminal.reset();
            }
        });
    }
    question(ui, t, whole, active);
    confirm_paste(ui, t, whole, active, todo);
}

fn sheet<T>(ui: &mut Ui, whole: Rect, content: impl FnOnce(&mut Ui) -> T) -> T {
    ui.painter()
        .rect_filled(whole, 0.0, Color32::from_black_alpha(90));
    let width = 420f32.min(whole.width() - 24.0);
    let at = pos2(
        whole.center().x - width / 2.0,
        whole.top() + whole.height() * 0.12,
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt("question")
            .max_rect(Rect::from_min_size(at, vec2(width, whole.height()))),
    );
    child.spacing_mut().item_spacing.y = 6.0;
    Frame::window(ui.style())
        .corner_radius(CornerRadius::same(12))
        .inner_margin(16)
        .show(&mut child, |ui| {
            ui.set_width(width - 32.0);
            content(ui)
        })
        .inner
}

/// `Some(true)` : validé ; `Some(false)` : annulé.
fn choose(ui: &mut Ui, action: &str, active: bool) -> Option<bool> {
    let mut out = None;
    ui.add_space(6.0);
    ui.with_layout(egui::Layout::right_to_left(Align::Min), |ui| {
        let go = egui::Button::new(RichText::new(action).color(Color32::WHITE)).fill(ACCENT);
        if ui.add(go).clicked() || active && ui.input(|i| i.key_pressed(Key::Enter)) {
            out = Some(true);
        }
        if ui.button("Annuler").clicked() || active && ui.input(|i| i.key_pressed(Key::Escape)) {
            out = Some(false);
        }
    });
    out
}

/// Question de la connexion : clé d'hôte, mot de passe, code…
fn question(ui: &mut Ui, t: &mut Tab, whole: Rect, active: bool) {
    let mut answers = std::mem::take(&mut t.answers);
    let done = t.question(|q| {
        answers.resize(q.fields.len(), String::new());
        sheet(ui, whole, |ui| {
            ui.heading(&q.title);
            ui.add(egui::Label::new(&q.detail).wrap());
            let first = ui.scope_id().with("réponse");
            for (i, (f, text)) in q.fields.iter().zip(&mut answers).enumerate() {
                let r = ui.add(
                    TextEdit::singleline(text)
                        .id(first.with(i))
                        .password(f.secret)
                        .hint_text(&f.label)
                        .desired_width(f32::INFINITY),
                );
                if i == 0 && active && ui.memory(|m| m.focused().is_none()) {
                    r.request_focus();
                }
            }
            // Accorder sa confiance demande un clic : Entrée, tapée trop vite, ne suffit pas.
            let quick = active && !q.fields.is_empty();
            choose(ui, &q.action, quick)
        })
    });
    match done {
        Some(Some(true)) => t.answer(Some(answers)),
        Some(Some(false)) => t.answer(None),
        Some(None) => t.answers = answers,
        None => {}
    }
}

fn target(t: Option<&Tab>) -> Target {
    let Some(t) = t.filter(|t| !t.is_dual()) else {
        return Target::Other;
    };
    match &t.services.desktop {
        None => Target::Terminal,
        Some(d) if d.wants_copies() => Target::Vnc,
        Some(_) => Target::Other,
    }
}

fn confirm_paste(ui: &mut Ui, t: &mut Tab, whole: Rect, active: bool, todo: &mut Vec<Action>) {
    let Some(text) = &t.terminal.paste else {
        return;
    };
    let done = sheet(ui, whole, |ui| {
        ui.heading(format!(
            "Coller {} lignes dans le terminal ?",
            text.trim_end().lines().count()
        ));
        let start: String = text.chars().take(400).collect();
        ui.add(egui::Label::new(RichText::new(start).monospace()).wrap());
        choose(ui, "Coller", active)
    });
    if done == Some(true) {
        todo.push(Action::Paste(t.id, text.clone()));
    }
    if done.is_some() {
        t.terminal.paste = None;
    }
}

fn find_bar(ui: &mut Ui, t: &mut Tab) {
    let Some(f) = &mut t.find else { return };
    let mut close = false;
    Frame::new()
        .fill(ui.visuals().panel_fill)
        .inner_margin(Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let r = ui.add(
                    TextEdit::singleline(&mut f.text)
                        .hint_text("Rechercher dans le terminal")
                        .desired_width(240.0),
                );
                if std::mem::take(&mut f.focus) {
                    r.request_focus();
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                let back = ui.input(|i| i.modifiers.shift);
                let up = ui.button("Précédent").clicked() || enter && !back;
                let down = ui.button("Suivant").clicked() || enter && back;
                if (up || down) && !f.text.is_empty() {
                    f.missing = !t.terminal.find(&f.text, up);
                }
                if enter {
                    r.request_focus();
                }
                if r.changed() {
                    f.missing = false;
                }
                if f.missing {
                    ui.label("Aucun résultat");
                }
                // Retirée des événements : le terminal reprend le clavier dans la même image.
                close = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
                close |= ui.button("Fermer").clicked();
            });
            ui.expand_to_include_x(ui.max_rect().right());
        });
    if close {
        t.find = None;
    }
}
