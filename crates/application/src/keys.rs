//! Raccourcis clavier : ceux d'origine, et ceux que l'utilisateur a changés.
use crate::{dialogs::modal, theme::Settings};
use eframe::egui::{self, Event, Key, KeyboardShortcut, ModifierNames, Modifiers, ScrollArea};
use std::collections::BTreeMap;

/// Raccourcis changés, sous leur nom ; `None` : retiré.
pub type Custom = BTreeMap<String, Option<KeyboardShortcut>>;

const MAC: bool = cfg!(target_os = "macos");
/// Ailleurs que sur Mac, Ctrl seul appartient au terminal.
const BASE: Modifiers = if MAC {
    Modifiers::COMMAND
} else {
    Modifiers::CTRL.plus(Modifiers::SHIFT)
};
/// Signes dont la place change d'un clavier à l'autre : avec Maj, certains deviendraient introuvables.
const SIGN: Modifiers = if MAC { BASE } else { Modifiers::CTRL };
const SHIFT: Modifiers = BASE.plus(Modifiers::SHIFT);
const ALT: Modifiers = BASE.plus(Modifiers::ALT);

const fn on(modifiers: Modifiers, key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(modifiers, key)
}

pub const ALL: [(&str, &str, KeyboardShortcut); 19] = [
    ("terminal", "Nouveau terminal", on(BASE, Key::T)),
    ("session", "Nouvelle session", on(BASE, Key::N)),
    ("palette", "Palette de commandes", on(BASE, Key::K)),
    ("fermer", "Fermer l'onglet", on(BASE, Key::W)),
    ("dupliquer", "Dupliquer l'onglet", on(BASE, Key::D)),
    ("reconnecter", "Reconnecter l'onglet", on(BASE, Key::R)),
    ("suivant", "Onglet suivant", on(Modifiers::CTRL, Key::Tab)),
    (
        "precedent",
        "Onglet précédent",
        on(Modifiers::CTRL.plus(Modifiers::SHIFT), Key::Tab),
    ),
    ("chercher", "Rechercher dans le terminal", on(BASE, Key::F)),
    ("sortie", "Enregistrer la sortie", on(SHIFT, Key::S)),
    ("lateral", "Barre latérale", on(ALT, Key::B)),
    ("un", "Un seul volet", on(ALT, Key::Num1)),
    ("colonnes", "Deux volets côte à côte", on(ALT, Key::Num2)),
    ("lignes", "Deux volets superposés", on(ALT, Key::Num3)),
    // Pas ⌥⌘4 : macOS ne le transmet pas sur un clavier français.
    ("grille", "Quatre volets", on(ALT, Key::G)),
    ("agrandir", "Agrandir le texte", on(SIGN, Key::Plus)),
    ("reduire", "Réduire le texte", on(SIGN, Key::Minus)),
    ("reglages", "Réglages", on(SIGN, Key::Comma)),
    // Sur Mac, le menu du système garde ⌘Q : celui-ci ne se change pas.
    ("quitter", "Quitter", on(BASE, Key::Q)),
];

pub fn get(custom: &Custom, id: &str) -> Option<KeyboardShortcut> {
    match custom.get(id) {
        Some(changed) => *changed,
        None => ALL.iter().find(|c| c.0 == id).map(|c| c.2),
    }
}

fn text(s: KeyboardShortcut) -> String {
    let words = ModifierNames {
        is_short: false,
        alt: "Alt",
        ctrl: "Ctrl",
        shift: "Maj",
        mac_cmd: "Cmd",
        mac_alt: "Option",
        concat: "+",
    };
    let key = match s.logical_key {
        Key::Plus => "+",
        Key::Minus => "-",
        Key::Comma => ",",
        k => k.name(),
    };
    if MAC {
        return ModifierNames::SYMBOLS.format(&s.modifiers, true) + key;
    }
    format!("{}+{key}", words.format(&s.modifiers, false))
}

/// Vide sans raccourci.
pub fn label(custom: &Custom, id: &str) -> String {
    get(custom, id).map_or_else(String::new, text)
}

/// Noms des commandes dont le raccourci vient d'être frappé.
/// Celles qui ne sont pas prêtes laissent la frappe au terminal ou au bureau distant.
pub fn pressed(
    ctx: &egui::Context,
    custom: &Custom,
    ready: impl Fn(&str) -> bool,
) -> Vec<&'static str> {
    let mut list: Vec<_> = ALL
        .iter()
        .filter(|c| ready(c.0))
        .filter_map(|c| Some((c.0, get(custom, c.0)?)))
        .collect();
    // « ⌘= » agrandit aussi : c'est la touche « + » sans Maj.
    if get(custom, "agrandir") == Some(on(SIGN, Key::Plus)) {
        list.push(("agrandir", on(SIGN, Key::Equals)));
    }
    // Les combinaisons les plus longues d'abord : egui ignore Maj et Option en trop.
    let extra = |m: Modifiers| usize::from(m.shift) + usize::from(m.alt) + usize::from(m.ctrl);
    list.sort_by_key(|(_, s)| std::cmp::Reverse(extra(s.modifiers)));
    ctx.input_mut(|i| {
        list.retain(|(_, s)| i.consume_shortcut(s));
    });
    list.into_iter().map(|(id, _)| id).collect()
}

/// Ce que le clavier vise, pour copier et coller ailleurs que sur Mac.
#[derive(Clone, Copy, PartialEq)]
pub enum Target {
    Field,
    /// Ctrl seul y reste au programme : il faut Maj.
    Terminal,
    /// Bureau sans presse-papiers commun : le texte doit partir avant Ctrl+V.
    Vnc,
    Other,
}

#[derive(Debug, PartialEq)]
enum Edit {
    Copy,
    Cut,
    Paste,
}

fn digit(e: &mut Event) {
    if let Event::Key {
        key,
        physical_key: Some(place),
        modifiers: m,
        ..
    } = e
        && m.contains(ALT)
        && (Key::Num0..=Key::Num9).contains(place)
    {
        *key = *place;
    }
}

fn edit(e: &Event, target: Target) -> Option<Edit> {
    let Event::Key {
        key,
        pressed: true,
        modifiers: m,
        ..
    } = e
    else {
        return None;
    };
    let held = (m.ctrl, m.shift, m.alt);
    let text = target != Target::Vnc && target != Target::Other;
    let letters = match target {
        Target::Field => m.ctrl && !m.alt,
        Target::Terminal => held == (true, true, false),
        Target::Vnc => held == (true, false, false) && *key == Key::V,
        Target::Other => false,
    };
    match key {
        Key::C if letters => Some(Edit::Copy),
        Key::X if letters && target == Target::Field => Some(Edit::Cut),
        Key::V if letters => Some(Edit::Paste),
        Key::Insert if text && held == (true, false, false) => Some(Edit::Copy),
        Key::Insert if text && held == (false, true, false) => Some(Edit::Paste),
        _ => None,
    }
}

/// Prépare les frappes ailleurs que sur Mac. Les raccourcis d'édition, laissés bruts par la fenêtre pour que
/// Ctrl+C reste au terminal, sont traduits ; Ctrl+Maj+Alt+1 vaut 1 sur tout clavier, même si Maj y écrit « ! ».
// shortcut: Ctrl+V vers un bureau VNC est perdu si le presse-papiers n'a pas de texte, tant qu'egui ne dit pas qu'il est vide.
pub fn prepare(ctx: &egui::Context, elsewhere: Target) {
    if MAC {
        return;
    }
    let target = if ctx.text_edit_focused() {
        Target::Field
    } else {
        elsewhere
    };
    let mut paste = false;
    ctx.input_mut(|i| {
        i.events.retain_mut(|e| {
            digit(e);
            match edit(e, target) {
                Some(Edit::Copy) => *e = Event::Copy,
                Some(Edit::Cut) => *e = Event::Cut,
                Some(Edit::Paste) => {
                    paste = true;
                    return false;
                }
                None => {}
            }
            true
        });
    });
    if paste {
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
    }
}

/// Combinaison frappée, ramenée à la forme de ceux d'origine.
fn recorded(e: &Event) -> Option<KeyboardShortcut> {
    let Event::Key {
        key,
        pressed: true,
        modifiers: m,
        ..
    } = e
    else {
        return None;
    };
    let modifiers = Modifiers {
        alt: m.alt,
        ctrl: m.ctrl,
        shift: m.shift,
        mac_cmd: false,
        command: MAC && m.mac_cmd,
    };
    Some(on(modifiers, *key))
}

/// Pourquoi cette combinaison ne peut pas servir à `id`.
fn refusal(custom: &Custom, id: &str, s: KeyboardShortcut) -> Option<String> {
    let m = s.modifiers;
    let function = (Key::F1..=Key::F35).contains(&s.logical_key);
    let sign = [Key::Plus, Key::Minus, Key::Comma].contains(&s.logical_key);
    let free = function
        || m.command
        || (m.ctrl && sign)
        || (m.ctrl && (m.shift || m.alt || s.logical_key == Key::Tab));
    if !free {
        let need = if MAC { "⌘" } else { "Ctrl+Maj ou Ctrl+Alt" };
        return Some(format!(
            "{} est réservé à la saisie : ajoutez {need}, ou prenez une touche F1 à F12.",
            text(s)
        ));
    }
    let edit = [Key::A, Key::C, Key::V, Key::X].contains(&s.logical_key);
    if m == BASE && edit {
        return Some(format!("{} sert à copier et coller.", text(s)));
    }
    let used = ALL
        .iter()
        .find(|c| c.0 != id && get(custom, c.0) == Some(s))?;
    Some(format!("{} sert déjà à « {} ».", text(s), used.1))
}

/// Raccourci en cours de saisie, et dernier refus.
#[derive(Default)]
pub struct Editor {
    waiting: Option<&'static str>,
    problem: String,
}

impl Editor {
    /// Faux : à fermer.
    pub fn show(&mut self, ctx: &egui::Context, settings: &mut Settings) -> bool {
        let custom = &mut settings.shortcuts;
        if let Some(id) = self.waiting {
            let hit = ctx.input_mut(|i| {
                let hit = i.events.iter().find_map(recorded);
                i.events.retain(|e| !matches!(e, Event::Key { .. }));
                hit
            });
            if let Some(s) = hit {
                self.problem.clear();
                let alone = s.modifiers == Modifiers::NONE;
                match s.logical_key {
                    Key::Escape if alone => self.waiting = None,
                    Key::Backspace | Key::Delete if alone => {
                        custom.insert(id.into(), None);
                        self.waiting = None;
                    }
                    _ => match refusal(custom, id, s) {
                        Some(why) => self.problem = why,
                        None => {
                            custom.insert(id.into(), Some(s));
                            self.waiting = None;
                        }
                    },
                }
            }
        }
        let r = modal(ctx, "raccourcis").show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading("Raccourcis clavier");
            ui.label("Cliquez sur un raccourci, puis tapez le nouveau. Retour arrière le retire, Échap annule.");
            ui.colored_label(ui.visuals().warn_fg_color, &self.problem);
            ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                egui::Grid::new("raccourcis")
                    .num_columns(3)
                    .striped(true)
                    .min_col_width(110.0)
                    .show(ui, |ui| {
                        for (id, name, _) in ALL.iter().filter(|c| c.0 != "quitter") {
                            ui.label(*name);
                            let on = self.waiting == Some(id);
                            let shown = match label(custom, id) {
                                _ if on => "Tapez…".into(),
                                s if s.is_empty() => "Aucun".into(),
                                s => s,
                            };
                            let r = ui.add(egui::Button::selectable(on, shown).frame_when_inactive(true));
                            crate::view::name(&r, &format!("Raccourci de {name}"), on);
                            if r.clicked() {
                                self.waiting = (!on).then_some(id);
                                self.problem.clear();
                            }
                            if custom.contains_key(*id) && ui.small_button("D'origine").clicked() {
                                let first = custom.remove(*id);
                                // Pris entre-temps par une autre commande : il resterait en double.
                                let back = get(custom, id).and_then(|s| refusal(custom, id, s));
                                if let Some(why) = back {
                                    custom.insert((*id).into(), first.flatten());
                                    self.problem = why;
                                }
                            }
                            ui.end_row();
                        }
                    });
            });
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let close = ui.button("Fermer").clicked();
                if !custom.is_empty() && ui.button("Tout remettre d'origine").clicked() {
                    custom.clear();
                    self.problem.clear();
                }
                close
            })
            .inner
        });
        !r.inner && (self.waiting.is_some() || !r.should_close())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: Key, modifiers: Modifiers) -> egui::Context {
        let ctx = egui::Context::default();
        ctx.input_mut(|i| {
            i.events.push(Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            });
        });
        ctx
    }

    #[test]
    fn digits_do_not_depend_on_the_keyboard() {
        let mut e = Event::Key {
            key: Key::Exclamationmark,
            physical_key: Some(Key::Num1),
            pressed: true,
            repeat: false,
            modifiers: ALT,
        };
        digit(&mut e);
        assert!(matches!(e, Event::Key { key: Key::Num1, .. }));
    }

    #[test]
    fn copy_and_paste_leave_ctrl_c_to_the_terminal() {
        let hit = |key, modifiers, target| {
            press(key, modifiers).input(|i| edit(i.events.last().unwrap(), target))
        };
        let (ctrl, shift) = (Modifiers::CTRL, Modifiers::SHIFT);
        let both = ctrl.plus(shift);
        use Target::{Field, Other, Terminal, Vnc};
        assert_eq!(hit(Key::C, ctrl, Terminal), None);
        assert_eq!(hit(Key::V, ctrl, Terminal), None);
        assert_eq!(hit(Key::C, both, Terminal), Some(Edit::Copy));
        assert_eq!(hit(Key::V, both, Terminal), Some(Edit::Paste));
        assert_eq!(hit(Key::Insert, shift, Terminal), Some(Edit::Paste));
        assert_eq!(hit(Key::X, ctrl, Field), Some(Edit::Cut));
        assert_eq!(hit(Key::V, ctrl.plus(Modifiers::ALT), Field), None);
        assert_eq!(hit(Key::V, ctrl, Vnc), Some(Edit::Paste));
        assert_eq!(hit(Key::C, ctrl, Vnc), None);
        assert_eq!(hit(Key::V, ctrl, Other), None);
    }

    #[test]
    fn shortcuts_can_be_changed_without_conflict() {
        let mut custom = Custom::new();
        for (i, a) in ALL.iter().enumerate() {
            assert!(ALL[i + 1..].iter().all(|b| a.2 != b.2), "{}", a.1);
            assert_eq!(refusal(&custom, a.0, a.2), None, "{}", a.1);
        }
        assert!(refusal(&custom, "session", on(BASE, Key::T)).is_some());
        assert!(refusal(&custom, "session", on(BASE, Key::Q)).is_some());
        assert!(refusal(&custom, "session", on(BASE, Key::C)).is_some());
        for typed in [
            Modifiers::NONE,
            Modifiers::CTRL,
            Modifiers::ALT,
            Modifiers::SHIFT,
        ] {
            assert!(refusal(&custom, "session", on(typed, Key::Y)).is_some());
        }
        // « T » retiré du terminal devient libre pour les sessions.
        custom.insert("terminal".into(), None);
        assert_eq!(refusal(&custom, "session", on(BASE, Key::T)), None);
        custom.insert("session".into(), Some(on(BASE, Key::T)));
        let saved = serde_json::to_string(&custom).unwrap();
        assert_eq!(serde_json::from_str::<Custom>(&saved).unwrap(), custom);
        assert_eq!(
            pressed(&press(Key::T, BASE), &custom, |_| true),
            ["session"]
        );
        assert!(pressed(&press(Key::N, BASE), &custom, |_| true).is_empty());
    }

    #[test]
    fn longest_first() {
        let none = Custom::new();
        let back = Modifiers::CTRL | Modifiers::SHIFT;
        assert_eq!(
            pressed(&press(Key::Tab, back), &none, |_| true),
            ["precedent"]
        );
    }
}
