//! Couleurs, polices et réglages de l'utilisateur.
use crate::terminal::{BOLD, ITALIC, Look};
use alacritty_terminal::vte::ansi::CursorShape;
use eframe::egui::{
    self, Color32, FontData, FontDefinitions, FontFamily, Stroke, TextStyle, ThemePreference,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::PathBuf, sync::Arc};
use systeme::Mono;

#[derive(Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Cursor {
    #[default]
    Block,
    Underline,
    Bar,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    pub scheme: String,
    pub font_size: f32,
    pub cursor: Cursor,
    pub scrollback: usize,
    pub highlight: bool,
    pub sidebar: bool,
    pub recent: Vec<String>,
    /// Sessions ouvertes, proposées au lancement suivant.
    pub open: Vec<String>,
    /// Dossiers créés à la main : ils restent même sans session.
    pub folders: BTreeSet<String>,
    /// Statistiques affichées sur les bureaux à distance.
    pub stats: bool,
    pub shortcuts: crate::keys::Custom,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            scheme: SCHEMES[0].name.into(),
            font_size: 13.0,
            cursor: Cursor::Block,
            scrollback: 10_000,
            highlight: true,
            sidebar: true,
            recent: Vec::new(),
            open: Vec::new(),
            folders: BTreeSet::new(),
            stats: false,
            shortcuts: crate::keys::Custom::new(),
        }
    }
}

impl Settings {
    fn path() -> PathBuf {
        systeme::data().join("reglages.json")
    }
    /// Illisibles : ceux par défaut. Ce ne sont que des préférences.
    pub fn load() -> Self {
        std::fs::read(Self::path())
            .ok()
            .and_then(|d| serde_json::from_slice(&d).ok())
            .unwrap_or_default()
    }
    pub fn save(&self) -> std::io::Result<()> {
        coeur::stockage::write_private(&Self::path(), &serde_json::to_vec_pretty(self)?)
    }
    pub fn look(&self, dark: bool, bold_font: bool) -> Look {
        let scheme = SCHEMES
            .iter()
            .find(|s| s.name == self.scheme)
            .unwrap_or(&SCHEMES[0]);
        let hex = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
        let (background, foreground) = scheme.colors.unwrap_or(if dark {
            (0x1B1D22, 0xEBEBEB)
        } else {
            (0xFCFCFC, 0x1F1F1F)
        });
        Look {
            size: self.font_size.clamp(8.0, 32.0),
            highlight: self.highlight,
            stats: self.stats,
            cursor: match self.cursor {
                Cursor::Block => CursorShape::Block,
                Cursor::Underline => CursorShape::Underline,
                Cursor::Bar => CursorShape::Beam,
            },
            background: hex(background),
            foreground: hex(foreground),
            ansi: scheme.ansi,
            bold_font,
        }
    }
}

/// Jeu de couleurs du terminal. Sans fond, le thème clair ou sombre décide.
pub struct Scheme {
    pub name: &'static str,
    colors: Option<(u32, u32)>,
    ansi: [u32; 16],
}

const ANSI: [u32; 16] = [
    0x2B2B2B, 0xD0453F, 0x3F9E4D, 0xB98A1C, 0x3C7FD6, 0xA658C4, 0x2A9AA8, 0xBFBFBF, 0x7A7A7A,
    0xEE6A62, 0x5CC16B, 0xDDAE3A, 0x64A2F0, 0xC47FE0, 0x4DBFCD, 0xF2F2F2,
];
const SOLARIZED: [u32; 16] = [
    0x073642, 0xDC322F, 0x859900, 0xB58900, 0x268BD2, 0xD33682, 0x2AA198, 0xEEE8D5, 0x002B36,
    0xCB4B16, 0x586E75, 0x657B83, 0x839496, 0x6C71C4, 0x93A1A1, 0xFDF6E3,
];

pub const SCHEMES: [Scheme; 7] = [
    Scheme {
        name: "Automatique",
        colors: None,
        ansi: ANSI,
    },
    Scheme {
        name: "Solarized sombre",
        colors: Some((0x002B36, 0x839496)),
        ansi: SOLARIZED,
    },
    Scheme {
        name: "Solarized clair",
        colors: Some((0xFDF6E3, 0x657B83)),
        ansi: SOLARIZED,
    },
    Scheme {
        name: "Dracula",
        colors: Some((0x282A36, 0xF8F8F2)),
        ansi: [
            0x21222C, 0xFF5555, 0x50FA7B, 0xF1FA8C, 0xBD93F9, 0xFF79C6, 0x8BE9FD, 0xF8F8F2,
            0x6272A4, 0xFF6E6E, 0x69FF94, 0xFFFFA5, 0xD6ACFF, 0xFF92DF, 0xA4FFFF, 0xFFFFFF,
        ],
    },
    Scheme {
        name: "Nord",
        colors: Some((0x2E3440, 0xD8DEE9)),
        ansi: [
            0x3B4252, 0xBF616A, 0xA3BE8C, 0xEBCB8B, 0x81A1C1, 0xB48EAD, 0x88C0D0, 0xE5E9F0,
            0x4C566A, 0xBF616A, 0xA3BE8C, 0xEBCB8B, 0x81A1C1, 0xB48EAD, 0x8FBCBB, 0xECEFF4,
        ],
    },
    Scheme {
        name: "Gruvbox",
        colors: Some((0x282828, 0xEBDBB2)),
        ansi: [
            0x282828, 0xCC241D, 0x98971A, 0xD79921, 0x458588, 0xB16286, 0x689D6A, 0xA89984,
            0x928374, 0xFB4934, 0xB8BB26, 0xFABD2F, 0x83A598, 0xD3869B, 0x8EC07C, 0xEBDBB2,
        ],
    },
    Scheme {
        name: "Noir et vert",
        colors: Some((0x000000, 0x33E05A)),
        ansi: ANSI,
    },
];

/// Couleurs d'onglet, sous les noms du format 0.10.
pub const TAB_COLORS: [(&str, Color32); 6] = [
    ("Rouge", Color32::from_rgb(235, 78, 72)),
    ("Orange", Color32::from_rgb(242, 146, 44)),
    ("Jaune", Color32::from_rgb(232, 194, 48)),
    ("Vert", Color32::from_rgb(72, 184, 92)),
    ("Bleu", Color32::from_rgb(58, 134, 246)),
    ("Violet", Color32::from_rgb(166, 92, 222)),
];
pub fn tab_color(name: &str) -> Option<Color32> {
    TAB_COLORS.iter().find(|c| c.0 == name).map(|c| c.1)
}

pub const ACCENT: Color32 = Color32::from_rgb(40, 122, 240);

/// Icônes de l'interface. Certains Linux n'ont pas de police d'emojis, ou dessinent ⭐ et ⚙ en noir et blanc.
/// Extrait de Noto Color Emoji (licence OFL, voir `polices/`) ; à refaire quand une icône s'ajoute, l'essai le dit :
/// `pyftsubset NotoColorEmoji.ttf --text-file=icones.txt --layout-features="" --output-file=emojis.ttf`
#[cfg(any(not(target_os = "macos"), test))]
const EMOJIS: &[u8] = include_bytes!("../polices/emojis.ttf");

/// Installe la première police complète. Vrai si le gras est disponible.
pub fn fonts(ctx: &egui::Context, candidates: &[Mono]) -> bool {
    let mut f = FontDefinitions::default();
    let fallback = f.families[&FontFamily::Monospace].clone();
    let found = candidates.iter().find_map(|m| {
        let read = |(path, index): &(PathBuf, u32)| {
            let mut d = FontData::from_owned(std::fs::read(path).ok()?);
            d.index = *index;
            Some(d)
        };
        let regular = read(&m.regular)?;
        // Debian livre DejaVu sans son italique.
        let italic = read(&m.italic).unwrap_or_else(|| regular.clone());
        Some([regular, read(&m.bold)?, italic])
    });
    let bold = found.is_some();
    let mut chains = [fallback.clone(), fallback.clone(), fallback];
    if let Some(faces) = found {
        for ((face, name), chain) in faces
            .into_iter()
            .zip(["fixe", BOLD, ITALIC])
            .zip(&mut chains)
        {
            f.font_data.insert(name.into(), Arc::new(face));
            chain.insert(0, name.into());
        }
    }
    let [regular, strong, italic] = chains;
    f.families.insert(FontFamily::Monospace, regular);
    f.families.insert(FontFamily::Name(BOLD.into()), strong);
    f.families.insert(FontFamily::Name(ITALIC.into()), italic);
    if let Some(d) = systeme::system()
        .interface_font()
        .and_then(|p| std::fs::read(p).ok())
    {
        f.font_data
            .insert("interface".into(), Arc::new(FontData::from_owned(d)));
        f.families
            .get_mut(&FontFamily::Proportional)
            .unwrap()
            .insert(0, "interface".into());
    }
    #[cfg(not(target_os = "macos"))]
    {
        f.font_data
            .insert("emojis".into(), Arc::new(FontData::from_static(EMOJIS)));
        f.families
            .get_mut(&FontFamily::Proportional)
            .unwrap()
            .push("emojis".into());
    }
    ctx.set_fonts(f);
    bold
}

pub fn apply(ctx: &egui::Context, theme: Theme) {
    ctx.set_theme(match theme {
        Theme::System => ThemePreference::System,
        Theme::Light => ThemePreference::Light,
        Theme::Dark => ThemePreference::Dark,
    });
}

pub fn style(ctx: &egui::Context) {
    for (theme, window, card, field, line, ink) in [
        (
            egui::Theme::Dark,
            Color32::from_rgb(38, 40, 46),
            Color32::from_rgb(27, 29, 34),
            Color32::from_rgb(48, 51, 59),
            Color32::from_white_alpha(22),
            Color32::from_gray(212),
        ),
        (
            egui::Theme::Light,
            Color32::from_rgb(232, 234, 239),
            Color32::from_rgb(252, 252, 252),
            Color32::from_rgb(238, 240, 244),
            Color32::from_black_alpha(28),
            Color32::from_gray(45),
        ),
    ] {
        ctx.style_mut_of(theme, |s| {
            let v = &mut s.visuals;
            v.panel_fill = window;
            v.window_fill = window;
            v.extreme_bg_color = card;
            v.text_edit_bg_color = Some(field);
            v.widgets.noninteractive.fg_stroke.color = ink;
            v.widgets.inactive.fg_stroke.color = ink;
            v.widgets.inactive.bg_fill = field;
            v.widgets.inactive.weak_bg_fill = field;
            v.widgets.inactive.bg_stroke = Stroke::new(1.0, line);
            v.window_stroke = Stroke::new(1.0, line);
            v.window_corner_radius = 12.into();
            v.menu_corner_radius = 10.into();
            v.selection.bg_fill = ACCENT.gamma_multiply(0.55);
            v.hyperlink_color = ACCENT;
            for w in [
                &mut v.widgets.noninteractive,
                &mut v.widgets.inactive,
                &mut v.widgets.hovered,
                &mut v.widgets.active,
                &mut v.widgets.open,
            ] {
                w.corner_radius = 7.into();
            }
            v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, line);
            s.spacing.button_padding = egui::vec2(9.0, 4.0);
            s.spacing.item_spacing = egui::vec2(8.0, 6.0);
            s.spacing.interact_size.y = 24.0;
            for (style, size) in [
                (TextStyle::Body, 13.0),
                (TextStyle::Button, 13.0),
                (TextStyle::Small, 11.0),
                (TextStyle::Heading, 18.0),
            ] {
                if let Some(f) = s.text_styles.get_mut(&style) {
                    f.size = size;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_in_the_bundled_font() {
        let mut f = FontDefinitions::empty();
        f.font_data
            .insert("emojis".into(), Arc::new(FontData::from_static(EMOJIS)));
        f.families
            .insert(FontFamily::Proportional, vec!["emojis".into()]);
        let mut all = egui::epaint::text::Fonts::new(Default::default(), f);
        let mut fonts = all.with_pixels_per_point(1.0);
        for krate in ["application", "systeme", "coeur"] {
            let folder = format!("{}/../{krate}/src", env!("CARGO_MANIFEST_DIR"));
            for file in std::fs::read_dir(folder).unwrap() {
                let path = file.unwrap().path();
                for c in std::fs::read_to_string(&path).unwrap().chars() {
                    let icon = ('\u{2600}'..'\u{e000}').contains(&c) || c >= '\u{1f000}';
                    assert!(
                        !icon || fonts.has_glyph(&egui::FontId::default(), c),
                        "{c} ({}) manque dans polices/emojis.ttf",
                        path.display()
                    );
                }
            }
        }
    }
}
