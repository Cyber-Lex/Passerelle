//! Bureau distant, quel que soit le protocole : une image partagée et des gestes à transmettre.
use std::sync::Mutex;

/// Forme du pointeur voulue par le serveur ; pixels RGBA, alpha prémultiplié.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Pointer {
    #[default]
    Arrow,
    Hidden,
    Image {
        size: [usize; 2],
        hot: [usize; 2],
        rgba: Vec<u8>,
    },
}

/// Zone de l'image : gauche, haut, droite, bas ; droite et bas exclus.
pub type Zone = [usize; 4];

/// Image du bureau, un pixel par `0x00RRGGBB`.
#[derive(Default)]
pub struct Picture {
    pub size: [usize; 2],
    pub pixels: Vec<u32>,
    /// Partie changée depuis le dernier affichage.
    pub dirty: Option<Zone>,
    pub pointer: Pointer,
    /// Texte copié sur le serveur, à mettre dans le presse-papiers.
    pub copied: Option<String>,
    /// Affiché par-dessus l'image, par exemple pendant une reconnexion.
    pub message: String,
}

impl Picture {
    pub fn resize(&mut self, width: usize, height: usize) {
        if self.size != [width, height] {
            self.size = [width, height];
            self.pixels = vec![0; width * height];
            self.dirty = Some([0, 0, width, height]);
        }
    }
    pub fn touch(&mut self, z: Zone) {
        let d = self.dirty.unwrap_or(z);
        self.dirty = Some([
            d[0].min(z[0]),
            d[1].min(z[1]),
            d[2].max(z[2]),
            d[3].max(z[3]),
        ]);
    }
    /// Comme `blit`, depuis des octets R, V, B, A.
    pub fn blit_rgba(&mut self, x: usize, y: usize, width: usize, source: &[u8]) -> bool {
        let source = source.as_chunks::<4>().0;
        if width == 0 || source.is_empty() {
            return true;
        }
        let height = source.len() / width;
        if x + width > self.size[0] || y + height > self.size[1] {
            return false;
        }
        for (i, row) in source.chunks_exact(width).enumerate() {
            let at = (y + i) * self.size[0] + x;
            for (to, [r, g, b, _]) in self.pixels[at..at + width].iter_mut().zip(row) {
                *to = u32::from_be_bytes([0, *r, *g, *b]);
            }
        }
        self.touch([x, y, x + width, y + height]);
        true
    }
    /// Pose un rectangle ; faux s'il déborde.
    pub fn blit(&mut self, x: usize, y: usize, width: usize, source: &[u32]) -> bool {
        if width == 0 || source.is_empty() {
            return true;
        }
        let height = source.len() / width;
        if x + width > self.size[0] || y + height > self.size[1] {
            return false;
        }
        for (i, row) in source.chunks_exact(width).enumerate() {
            let at = (y + i) * self.size[0] + x;
            self.pixels[at..at + width].copy_from_slice(row);
        }
        self.touch([x, y, x + width, y + height]);
        true
    }
}

/// Mesures d'un bureau, relevées par l'interface.
#[derive(Debug, Clone, Copy, Default)]
pub struct Meter {
    /// Images et octets reçus depuis le début.
    pub frames: u64,
    pub bytes: u64,
    pub codec: &'static str,
    /// Temps de décodage d'une image, lissé.
    pub decode: std::time::Duration,
    /// Aller-retour mesuré à l'ouverture.
    pub trip: Option<std::time::Duration>,
    /// De la frappe ou du clic à l'image suivante, lissé.
    pub reaction: Option<std::time::Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

/// Touche : son code PC (jeu 1, `0xe0` devant pour les touches étendues), et la lettre d'un raccourci.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub code: u16,
    pub letter: Option<char>,
}

pub const CTRL: Key = special(0x1d);
pub const SHIFT: Key = special(0x2a);
pub const ALT: Key = special(0x38);
pub const DELETE: Key = special(0xe053);

pub const fn special(code: u16) -> Key {
    Key { code, letter: None }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// Caractères tapés, accents compris : indépendants de la disposition du clavier distant.
    Text(String),
    Key(Key, bool),
    /// Position en pixels du bureau distant.
    Move(u16, u16),
    Button(Button, bool),
    /// 120 par cran, positif vers le haut ou la droite.
    Wheel {
        vertical: bool,
        units: i16,
    },
    /// Taille voulue en pixels, et zoom en pour cent.
    Size(u16, u16, u32),
    /// Texte copié sur cet ordinateur.
    Copied(String),
}

/// Côté commande d'un bureau. Aucun appel ne bloque : l'interface s'en sert à chaque image.
pub trait Desktop: Send + Sync {
    fn picture(&self) -> &Mutex<Picture>;
    fn act(&self, act: Act);
    /// Le bureau prend la taille de l'onglet, en pixels de l'écran ou en points.
    fn follows(&self) -> Follow;
    /// Vrai si le texte copié passe par `Act::Copied` ; faux si le protocole lit lui-même le presse-papiers.
    fn wants_copies(&self) -> bool;
    /// `None` : ce protocole ne mesure rien.
    fn meter(&self) -> Option<Meter> {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Follow {
    No,
    /// Finesse de l'écran. Zoom en pour cent, zéro pour celui de l'écran.
    Pixels(u32),
    Points,
}

/// Ctrl+Alt+Suppr, pour l'écran d'ouverture de session.
pub fn ctrl_alt_delete() -> [Act; 6] {
    [
        Act::Key(CTRL, true),
        Act::Key(ALT, true),
        Act::Key(DELETE, true),
        Act::Key(DELETE, false),
        Act::Key(ALT, false),
        Act::Key(CTRL, false),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blit_grows_the_dirty_zone_and_refuses_overflow() {
        let mut p = Picture::default();
        p.resize(4, 3);
        p.dirty = None;
        assert!(p.blit(1, 1, 2, &[7, 8, 9, 10]));
        assert_eq!(p.dirty, Some([1, 1, 3, 3]));
        assert_eq!(p.pixels[5..7], [7, 8]);
        assert_eq!(p.pixels[9..11], [9, 10]);
        assert!(p.blit(0, 0, 1, &[1]));
        assert_eq!(p.dirty, Some([0, 0, 3, 3]));
        assert!(!p.blit(3, 0, 2, &[1, 2]));
        assert!(!p.blit(0, 2, 1, &[1, 2]));
        assert!(p.blit_rgba(3, 2, 1, &[1, 2, 3, 255]));
        assert_eq!(p.pixels[11], 0x01_0203);
        assert!(!p.blit_rgba(3, 2, 2, &[0; 8]));
    }
}
