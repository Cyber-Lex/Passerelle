//! Fenêtres posées sur l'application : palette, réglages, confirmations, éditeur de session.
use crate::{
    app::{Action, App, Layout},
    art,
    editor::{Editor, tunnel_row},
    files::{Prompt, prompt},
    theme::{Cursor, SCHEMES, Settings, Theme},
    view::{own_tools, system_tools},
};
use coeur::{
    Session,
    recherche::score,
    session::{Kind, Tunnel, TunnelKind},
    stockage::Macro,
};
use eframe::egui::{
    self, Align, Color32, Id, Key, Modal, RichText, ScrollArea, TextEdit, Ui, vec2,
};
use std::sync::{Arc, Mutex};

pub enum Dialog {
    Editor(Box<Editor>),
    Palette {
        text: String,
        index: usize,
    },
    Settings,
    Shortcuts(crate::keys::Editor),
    Keygen(Box<Keygen>),
    Rename(u64, String),
    Macro(Macro),
    Folder(Vec<String>, String, String),
    /// Onglet, panneau de cet ordinateur, question et réponse en cours.
    Files(u64, bool, Prompt, String),
    /// Onglet, tunnel à ajouter, dernier problème.
    Tunnels(u64, Tunnel, Arc<Mutex<String>>),
    Confirm {
        title: String,
        detail: String,
        action: String,
        then: Box<Action>,
    },
}

impl Dialog {
    pub fn editor(s: Session, new: bool) -> Self {
        Self::Editor(Box::new(Editor::new(s, new)))
    }
    pub fn tunnels(tab: u64) -> Self {
        Self::Tunnels(tab, Tunnel::default(), Arc::default())
    }
    pub fn palette() -> Self {
        Self::Palette {
            text: String::new(),
            index: 0,
        }
    }
}

pub fn modal(ctx: &egui::Context, id: &str) -> Modal {
    let frame = egui::Frame::window(&ctx.global_style()).inner_margin(16);
    Modal::new(Id::unique(id)).frame(frame)
}

/// Boutons du bas : Annuler, puis l'action. `Some(true)` : validé.
fn buttons(ui: &mut Ui, action: &str) -> Option<bool> {
    let mut out = None;
    ui.add_space(8.0);
    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
        let ok = egui::Button::new(RichText::new(action).color(Color32::WHITE))
            .fill(crate::theme::ACCENT);
        if ui.add(ok).clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
            out = Some(true);
        }
        if ui.button("Annuler").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
            out = Some(false);
        }
    });
    out
}

/// Champ unique, qui prend le clavier à l'ouverture.
pub fn only_field(ui: &mut Ui, text: &mut String, hint: &str) {
    let r = ui.add(
        TextEdit::singleline(text)
            .hint_text(hint)
            .desired_width(f32::INFINITY),
    );
    if ui.memory(|m| m.focused().is_none()) {
        r.request_focus();
    }
}

impl App {
    pub fn dialogs(&mut self, ctx: &egui::Context) {
        if let Some(error) = &self.error {
            let mut close = false;
            modal(ctx, "erreur").show(ctx, |ui| {
                ui.set_width(420.0);
                ui.heading("Passerelle");
                ui.add_space(6.0);
                ui.label(error);
                ui.add_space(8.0);
                ui.vertical_centered_justified(|ui| close = ui.button("OK").clicked());
                close |= ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Escape));
            });
            if close {
                self.error = None;
            }
            return;
        }
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let keep = match &mut dialog {
            Dialog::Editor(editor) => editor.show(ctx, &mut self.todo),
            Dialog::Palette { text, index } => self.palette(ctx, text, index),
            Dialog::Settings => settings(ctx, &mut self.settings, &mut self.todo),
            Dialog::Shortcuts(editor) => editor.show(ctx, &mut self.settings),
            Dialog::Keygen(k) => k.show(ctx, &self.host(ctx).runtime),
            Dialog::Rename(id, name) => {
                let r = modal(ctx, "renommer").show(ctx, |ui| {
                    ui.set_width(320.0);
                    ui.heading("Renommer l'onglet");
                    only_field(ui, name, "Nom du serveur");
                    buttons(ui, "Valider")
                });
                if r.inner == Some(true) {
                    self.todo.push(Action::Renamed(*id, name.clone()));
                }
                r.inner.is_none()
            }
            Dialog::Macro(m) => {
                let r = modal(ctx, "macro").show(ctx, |ui| {
                    ui.set_width(460.0);
                    ui.heading("Modifier la macro");
                    ui.add(
                        TextEdit::singleline(&mut m.name)
                            .hint_text("Nom")
                            .desired_width(f32::INFINITY),
                    );
                    ui.label("Texte envoyé, une commande par ligne :");
                    // Entrée s'enregistre « \r », que le champ montre comme une fin de ligne.
                    let mut text = m.text.replace('\r', "\n");
                    let field = TextEdit::multiline(&mut text)
                        .code_editor()
                        .desired_rows(8)
                        .desired_width(f32::INFINITY);
                    if ui.add(field).changed() {
                        m.text = text.replace('\n', "\r");
                    }
                    let (mut save, mut cancel) = (false, ui.input(|i| i.key_pressed(Key::Escape)));
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        save = ui.button("Enregistrer").clicked();
                        cancel |= ui.button("Annuler").clicked();
                    });
                    save.then_some(true).or(cancel.then_some(false))
                });
                if r.inner == Some(true) {
                    self.todo.push(Action::SaveMacro(m.clone()));
                }
                r.inner.is_none()
            }
            Dialog::Folder(ids, parent, name) => {
                let r = modal(ctx, "dossier").show(ctx, |ui| {
                    ui.set_width(320.0);
                    ui.heading("Nouveau dossier");
                    if parent.is_empty() {
                        ui.label("« Production/Web » crée un dossier dans un autre.");
                    } else {
                        ui.label(format!("Dans « {parent} »"));
                    }
                    only_field(ui, name, "Nom");
                    buttons(
                        ui,
                        if ids.is_empty() {
                            "Créer"
                        } else {
                            "Déplacer"
                        },
                    )
                });
                // Sans nom, une session irait à la racine ou dans le dossier parent : rien n'est fait.
                if r.inner == Some(true) && !name.trim().is_empty() {
                    let folder = format!("{parent}/{name}");
                    self.todo.push(Action::AddFolder(folder.clone()));
                    if !ids.is_empty() {
                        self.todo.push(Action::MoveTo(ids.clone(), folder));
                    }
                }
                r.inner.is_none()
            }
            Dialog::Files(tab, local, what, text) => {
                let r = modal(ctx, "fichier").show(ctx, |ui| {
                    ui.set_width(340.0);
                    prompt(ui, what, text);
                    buttons(ui, "Valider")
                });
                if r.inner == Some(true) {
                    let answer = crate::files::Cmd::Answer(what.clone(), text.clone());
                    self.todo.push(Action::Files(*tab, *local, answer));
                }
                r.inner.is_none()
            }
            Dialog::Tunnels(tab, draft, problem) => self.tunnels(ctx, *tab, draft, problem),
            Dialog::Confirm {
                title,
                detail,
                action,
                then,
            } => {
                let r = modal(ctx, "confirmer").show(ctx, |ui| {
                    ui.set_width(400.0);
                    ui.heading(&*title);
                    ui.add_space(4.0);
                    ScrollArea::vertical()
                        .max_height(260.0)
                        .show(ui, |ui| ui.label(&*detail));
                    buttons(ui, action)
                });
                if r.inner == Some(true) {
                    self.todo.push((**then).clone());
                }
                r.inner.is_none()
            }
        };
        if keep {
            self.dialog = Some(dialog);
        }
    }

    /// Tunnels de la connexion, ajoutés et retirés sans la couper.
    fn tunnels(
        &mut self,
        ctx: &egui::Context,
        tab: u64,
        draft: &mut Tunnel,
        problem: &Arc<Mutex<String>>,
    ) -> bool {
        let runtime = self.host(ctx).runtime;
        let Some(tunnels) = self.tab(tab).and_then(|t| t.services.tunnels.clone()) else {
            return false;
        };
        let report = |r: Result<(), connexions::Error>, to: &Mutex<String>| {
            *to.lock().unwrap() = r.err().map_or_else(String::new, |e| e.to_string());
        };
        let r = modal(ctx, "tunnels").show(ctx, |ui| {
            ui.set_width(620.0);
            ui.heading("Tunnels de cette connexion");
            ui.add_space(6.0);
            let list = tunnels.list();
            if list.is_empty() {
                ui.label("Aucun tunnel ouvert.");
            }
            for t in list {
                ui.horizontal(|ui| {
                    art::icon(ui, "✅", 16.0);
                    let (port, to) = (t.listen_port, format!("{}:{}", t.host, t.port));
                    ui.label(match t.kind {
                        TunnelKind::Local => {
                            format!("Port {port} de cet ordinateur → {to}, vu du serveur")
                        }
                        TunnelKind::Remote => {
                            format!("Port {port} du serveur → {to}, vu de cet ordinateur")
                        }
                        TunnelKind::Dynamic => format!("Proxy SOCKS sur 127.0.0.1:{port}"),
                    });
                    if ui.small_button("Arrêter").clicked() {
                        let (tunnels, problem, ctx) =
                            (tunnels.clone(), problem.clone(), ctx.clone());
                        runtime.spawn(async move {
                            report(tunnels.stop(&t.id).await, &problem);
                            ctx.request_repaint();
                        });
                    }
                });
            }
            ui.separator();
            ui.horizontal(|ui| {
                tunnel_row(ui, draft);
                if ui.button("Ouvrir").clicked() {
                    let new = Tunnel {
                        id: coeur::session::new_id(),
                        ..draft.clone()
                    };
                    let (tunnels, problem, ctx) = (tunnels.clone(), problem.clone(), ctx.clone());
                    runtime.spawn(async move {
                        report(tunnels.start(new).await, &problem);
                        ctx.request_repaint();
                    });
                }
            });
            ui.small("Pour les ouvrir à chaque connexion : modifier la session, onglet Réseau.");
            ui.colored_label(ui.visuals().error_fg_color, &*problem.lock().unwrap());
            ui.vertical_centered_justified(|ui| ui.button("Fermer").clicked())
                .inner
        });
        !r.inner && !r.should_close()
    }

    fn entries(&self) -> Vec<(String, String, String, Action)> {
        let entry = |icon: &str, title: &str, detail: &str, a: Action| {
            (icon.to_string(), title.to_string(), detail.to_string(), a)
        };
        let mut all: Vec<_> = self
            .tabs
            .iter()
            .filter(|t| !t.detached)
            .map(|t| {
                entry(
                    art::session(&t.session),
                    t.title(),
                    "Onglet ouvert",
                    Action::Show(t.id),
                )
            })
            .collect();
        let mut sessions: Vec<_> = self.sessions.iter().collect();
        let recent = |s: &Session| self.settings.recent.iter().position(|r| *r == s.id);
        sessions.sort_by_key(|s| (recent(s).unwrap_or(99), s.title().to_lowercase()));
        all.extend(sessions.into_iter().map(|s| {
            let detail = [s.kind.label(), &s.host, &s.folder]
                .into_iter()
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            entry(
                art::session(s),
                s.title(),
                &detail,
                Action::OpenIds(vec![s.id.clone()]),
            )
        }));
        let command = "Commande";
        all.extend([
            entry(
                "écran bleu+#plus vert",
                "Nouvelle session",
                command,
                Action::New(Kind::Ssh),
            ),
            entry(
                "#chevron.right noir",
                "Nouveau terminal",
                command,
                Action::Shell(String::new(), String::new()),
            ),
            entry("⚙️", "Réglages", command, Action::Settings),
            entry("⌨️", "Raccourcis clavier", command, Action::Shortcuts),
            entry("🚇", "Tunnels SSH", command, Action::Tunnels),
            entry(
                "📡",
                "Outils réseau",
                command,
                Action::Network(self.current_host()),
            ),
            entry(
                "#square.split.2x2.fill orange",
                "MultiExec : écrire dans tous les terminaux visibles",
                command,
                Action::Broadcast(!self.broadcast),
            ),
            entry("🎬", "Enregistrer une macro", command, Action::Record),
            entry(
                "📦",
                "Exporter les sessions",
                command,
                Action::Export(self.sessions.iter().map(|s| s.id.clone()).collect()),
            ),
        ]);
        all.extend(
            Layout::ALL.map(|(l, name, icon)| entry(icon, name, "Affichage", Action::Split(l))),
        );
        all.extend(
            self.macros
                .iter()
                .map(|m| entry("🎬", &m.name, "Macro", Action::Play(m.id.clone()))),
        );
        let tools = own_tools().into_iter().chain(system_tools());
        all.extend(tools.map(|(name, icon, action)| entry(icon, name, "Outil", action)));
        all
    }

    /// Quelques lettres pour ouvrir une session, un onglet ou un outil.
    fn palette(&mut self, ctx: &egui::Context, text: &mut String, index: &mut usize) -> bool {
        let mut list: Vec<_> = self
            .entries()
            .into_iter()
            .filter_map(|e| Some((score(text, &format!("{} {}", e.1, e.2))?, e)))
            .collect();
        // Tri stable : à note égale, les onglets et les sessions récentes restent devant.
        list.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
        list.truncate(50);
        let (up, down, enter, escape) = ctx.input_mut(|i| {
            let mut hit = |k| i.consume_key(egui::Modifiers::NONE, k);
            (
                hit(Key::ArrowUp),
                hit(Key::ArrowDown),
                hit(Key::Enter),
                hit(Key::Escape),
            )
        });
        *index = (*index + usize::from(down))
            .saturating_sub(usize::from(up))
            .min(list.len().saturating_sub(1));
        let mut chosen = enter.then_some(*index);
        let r = modal(ctx, "palette").show(ctx, |ui| {
            ui.set_width(560.0);
            let field = ui.add(
                TextEdit::singleline(text)
                    .hint_text("Session, onglet, outil, macro…")
                    .font(egui::FontId::proportional(18.0))
                    .desired_width(f32::INFINITY),
            );
            field.request_focus();
            if field.changed() {
                *index = 0;
            }
            ScrollArea::vertical()
                .max_height(330.0)
                .min_scrolled_height(330.0)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (i, (_, (icon, title, detail, _))) in list.iter().enumerate() {
                        let row = crate::view::row(ui, icon, title, detail, 0.0, 32.0, i == *index);
                        if row.clicked() {
                            chosen = Some(i);
                        }
                        if i == *index && (up || down) {
                            row.scroll_to_me(None);
                        }
                    }
                    if list.is_empty() {
                        ui.label("Aucun résultat");
                    }
                });
        });
        if let Some((_, (.., action))) = chosen.and_then(|i| list.get(i)) {
            self.todo.push(action.clone());
            return false;
        }
        !escape && !r.should_close()
    }
}

fn settings(ctx: &egui::Context, s: &mut Settings, todo: &mut Vec<Action>) -> bool {
    let r = modal(ctx, "reglages").show(ctx, |ui| {
        ui.set_width(460.0);
        ui.heading("Réglages");
        ui.add_space(8.0);
        egui::Grid::new("reglages")
            .num_columns(2)
            .spacing(vec2(16.0, 10.0))
            .show(ui, |ui| {
                ui.label("Thème");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut s.theme, Theme::System, "Comme le système");
                    ui.selectable_value(&mut s.theme, Theme::Light, "Clair");
                    ui.selectable_value(&mut s.theme, Theme::Dark, "Sombre");
                });
                ui.end_row();
                ui.label("Couleurs du terminal");
                egui::ComboBox::from_id_salt("couleurs")
                    .selected_text(&s.scheme)
                    .width(200.0)
                    .show_ui(ui, |ui| {
                        for c in &SCHEMES {
                            ui.selectable_value(&mut s.scheme, c.name.to_string(), c.name);
                        }
                    });
                ui.end_row();
                ui.label("Taille du texte");
                ui.add(egui::Slider::new(&mut s.font_size, 8.0..=32.0).integer());
                ui.end_row();
                ui.label("Curseur");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut s.cursor, Cursor::Block, "Bloc");
                    ui.selectable_value(&mut s.cursor, Cursor::Underline, "Souligné");
                    ui.selectable_value(&mut s.cursor, Cursor::Bar, "Barre");
                });
                ui.end_row();
                ui.label("Lignes d'historique");
                ui.add(egui::DragValue::new(&mut s.scrollback).range(500..=200_000))
                    .on_hover_text("Pour les nouveaux onglets");
                ui.end_row();
            });
        ui.add_space(6.0);
        ui.checkbox(
            &mut s.highlight,
            "Colorer les mots importants (erreurs, avertissements, adresses…)",
        );
        ui.add_space(6.0);
        let keys = ui.button("Raccourcis clavier…").clicked();
        if keys {
            todo.push(Action::Shortcuts);
        }
        ui.add_space(8.0);
        let close = ui.vertical_centered_justified(|ui| ui.button("Fermer").clicked());
        close.inner || keys
    });
    !r.inner && !r.should_close()
}

type Made = Arc<Mutex<Option<Result<String, String>>>>;

/// Création d'une paire de clés SSH.
#[derive(Default)]
pub struct Keygen {
    name: Option<String>,
    rsa: bool,
    comment: String,
    phrase: String,
    again: String,
    working: bool,
    made: Made,
}

impl Keygen {
    fn show(&mut self, ctx: &egui::Context, runtime: &tokio::runtime::Handle) -> bool {
        let made = self.made.lock().unwrap().clone();
        self.working &= made.is_none();
        let folder = systeme::home().join(".ssh");
        let r = modal(ctx, "clés").show(ctx, |ui| {
            ui.set_width(480.0);
            ui.heading("Générateur de clés SSH");
            ui.add_space(6.0);
            if let Some(Ok(public)) = &made {
                let name = self.name.as_deref().unwrap_or_default();
                ui.label(format!("Clé enregistrée : {}", folder.join(name).display()));
                ui.label("Clé publique, à ajouter au fichier ~/.ssh/authorized_keys du serveur :");
                let mut shown = public.as_str();
                ui.add(
                    TextEdit::multiline(&mut shown)
                        .code_editor()
                        .desired_rows(3)
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(8.0);
                return ui
                    .horizontal(|ui| {
                        if ui.button("Copier la clé publique").clicked() {
                            ctx.copy_text(public.clone());
                        }
                        ui.button("Fermer").clicked()
                    })
                    .inner;
            }
            let usual = if self.rsa { "id_rsa" } else { "id_ed25519" };
            let mut name = self.name.clone().unwrap_or_else(|| usual.into());
            egui::Grid::new("clés")
                .num_columns(2)
                .spacing(vec2(16.0, 10.0))
                .show(ui, |ui| {
                    ui.label("Type");
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut self.rsa, false, "Ed25519 (conseillé)");
                        ui.selectable_value(&mut self.rsa, true, "RSA 4096");
                    });
                    ui.end_row();
                    ui.label("Fichier, dans ~/.ssh");
                    if ui.add(TextEdit::singleline(&mut name)).changed() {
                        self.name = Some(name.clone());
                    }
                    ui.end_row();
                    ui.label("Commentaire");
                    let hint = "Facultatif, visible dans la clé publique";
                    ui.add(TextEdit::singleline(&mut self.comment).hint_text(hint));
                    ui.end_row();
                    for (label, text) in [
                        ("Phrase secrète", &mut self.phrase),
                        ("Répéter la phrase", &mut self.again),
                    ] {
                        ui.label(label);
                        ui.add(TextEdit::singleline(text).password(true));
                        ui.end_row();
                    }
                });
            let clean = name.trim();
            let plain = std::path::Path::new(clean).file_name() == Some(clean.as_ref());
            let problem = if !plain {
                "Indiquez un simple nom de fichier."
            } else if self.phrase != self.again {
                "Les deux phrases sont différentes."
            } else {
                ""
            };
            if self.phrase.is_empty() {
                ui.small("Sans phrase secrète, quiconque copie le fichier peut se connecter à votre place.");
            }
            let failed = made.and_then(Result::err).unwrap_or_default();
            ui.colored_label(ui.visuals().error_fg_color, format!("{problem}{failed}"));
            if self.working {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Création en cours…");
                });
                return false;
            }
            match buttons(ui, "Créer") {
                Some(true) if problem.is_empty() => {
                    self.name = Some(clean.into());
                    self.working = true;
                    *self.made.lock().unwrap() = None;
                    let (made, ctx, path) = (self.made.clone(), ctx.clone(), folder.join(clean));
                    let (rsa, comment) = (self.rsa, self.comment.clone());
                    self.again.clear();
                    let phrase = std::mem::take(&mut self.phrase);
                    runtime.spawn_blocking(move || {
                        let r = connexions::cles::create(rsa, &comment, &phrase, &path);
                        *made.lock().unwrap() = Some(r.map_err(|e| e.to_string()));
                        ctx.request_repaint();
                    });
                    false
                }
                Some(false) => true,
                _ => false,
            }
        });
        !r.inner && (self.working || !r.should_close())
    }
}
