//! Icônes de Passerelle, dessinées ici ou composées d'emoji du système. Aucune image d'un autre logiciel.
//! Notation de la 0.10, gardée dans les sessions : « 🖥️ » un emoji ; « a+b » avec un second, plus petit, en bas à droite ;
//! « #symbole couleur » une pastille ; « écran couleur » et « dossier ».
use coeur::{Session, session::Kind};
use eframe::egui::{
    self, Align2, Color32, FontId, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui,
    vec2,
};

fn color(name: &str) -> Color32 {
    let (r, g, b) = match name {
        "rouge" => (235, 72, 66),
        "vert" => (58, 178, 84),
        "orange" => (245, 146, 40),
        "violet" => (98, 92, 220),
        "gris" => (142, 142, 147),
        "noir" => (46, 48, 54),
        "cyan" => (46, 170, 200),
        "jaune" => (240, 196, 40),
        _ => (36, 124, 240),
    };
    Color32::from_rgb(r, g, b)
}

pub fn paint(p: &Painter, r: Rect, spec: &str) {
    match spec.split_once('+') {
        Some((main, badge)) => {
            let s = r.width();
            draw(p, Rect::from_min_size(r.min, vec2(s, s) * 0.88), main);
            draw(
                p,
                Rect::from_min_size(r.min + vec2(s, s) * 0.46, vec2(s, s) * 0.54),
                badge,
            );
        }
        None => draw(p, r, spec),
    }
}

/// Icône décorative : le texte voisin la décrit déjà.
pub fn icon(ui: &mut Ui, spec: &str, size: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    paint(ui.painter(), rect, spec);
    response
}

fn draw(p: &Painter, r: Rect, spec: &str) {
    let s = r.width();
    let at = |x: f32, y: f32| r.min + vec2(x, y) * s;
    let zone = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(at(x, y), vec2(w, h) * s);
    let fill = |z: Rect, radius: f32, c: Color32| {
        p.rect(
            z,
            radius * s,
            c,
            Stroke::new((s * 0.03).max(0.5), c.lerp_to_gamma(Color32::BLACK, 0.4)),
            StrokeKind::Inside,
        );
    };
    if spec == "dossier" {
        let (back, front) = (
            Color32::from_rgb(232, 164, 36),
            Color32::from_rgb(255, 204, 72),
        );
        fill(zone(0.06, 0.14, 0.44, 0.4), 0.07, back);
        fill(zone(0.06, 0.24, 0.88, 0.6), 0.07, back);
        fill(zone(0.06, 0.34, 0.88, 0.52), 0.07, front);
    } else if let Some(c) = spec.strip_prefix("écran ") {
        let frame = Color32::from_gray(206);
        fill(zone(0.42, 0.7, 0.16, 0.18), 0.0, frame);
        fill(zone(0.26, 0.84, 0.48, 0.09), 0.04, frame);
        fill(zone(0.04, 0.08, 0.92, 0.68), 0.08, frame);
        fill(zone(0.12, 0.16, 0.76, 0.52), 0.03, color(c));
    } else if let Some(symbol) = spec.strip_prefix('#') {
        let (name, c) = symbol.split_once(' ').unwrap_or((symbol, ""));
        let tile = r.shrink(s * 0.06);
        p.rect_filled(tile, s * 0.22, color(c));
        self::symbol(p, tile.shrink(s * 0.2), name, Color32::WHITE);
    } else {
        // Un emoji déborde un peu de sa taille de police : 0,8 tient dans le carré.
        p.text(
            r.center(),
            Align2::CENTER_CENTER,
            spec,
            FontId::proportional(s * 0.8),
            // Seul symbole de la liste sans version en couleurs dans la police du système.
            if spec.starts_with('⚠') {
                Color32::from_rgb(240, 156, 36)
            } else {
                Color32::WHITE
            },
        );
    }
}

/// Symbole au trait, dans un carré.
pub fn symbol(p: &Painter, r: Rect, name: &str, c: Color32) {
    let s = r.width();
    let at = |x: f32, y: f32| r.min + vec2(x, y) * s;
    let pen = Stroke::new((s * 0.14).max(1.2), c);
    let thin = Stroke::new((s * 0.09).max(1.0), c);
    let line = |points: &[(f32, f32)]| {
        let points: Vec<Pos2> = points.iter().map(|&(x, y)| at(x, y)).collect();
        p.line(points, pen);
    };
    let arc = |center: Pos2, radius: f32, from: f32, to: f32, pen: Stroke| {
        let points = (0..=20)
            .map(|i| {
                let a = (from + (to - from) * i as f32 / 20.0).to_radians();
                center + vec2(a.cos(), a.sin()) * radius * s
            })
            .collect::<Vec<_>>();
        p.line(points, pen);
    };
    let cell = |x: f32, y: f32, w: f32, h: f32| {
        p.rect_filled(Rect::from_min_size(at(x, y), vec2(w, h) * s), s * 0.06, c);
    };
    match name {
        "plus" => {
            line(&[(0.5, 0.05), (0.5, 0.95)]);
            line(&[(0.05, 0.5), (0.95, 0.5)]);
        }
        "arrow.up" | "arrow.down" | "arrow.left" | "arrow.right" => {
            let turn = |x: f32, y: f32| match name {
                "arrow.up" => (x, y),
                "arrow.down" => (x, 1.0 - y),
                "arrow.left" => (y, x),
                _ => (1.0 - y, x),
            };
            line(&[turn(0.5, 0.95), turn(0.5, 0.08)]);
            line(&[turn(0.12, 0.45), turn(0.5, 0.07), turn(0.88, 0.45)]);
        }
        "arrow.up.to.line" | "arrow.down.to.line" => {
            let up = name == "arrow.up.to.line";
            let y = |v: f32| if up { 1.0 - v } else { v };
            line(&[(0.5, y(0.0)), (0.5, y(0.68))]);
            line(&[(0.18, y(0.38)), (0.5, y(0.7)), (0.82, y(0.38))]);
            line(&[(0.08, y(0.96)), (0.92, y(0.96))]);
        }
        "arrow.clockwise" => {
            arc(at(0.5, 0.52), 0.4, -40.0, 250.0, pen);
            line(&[(0.86, 0.0), (0.84, 0.3), (0.54, 0.28)]);
        }
        "pause.fill" => {
            cell(0.16, 0.08, 0.24, 0.84);
            cell(0.6, 0.08, 0.24, 0.84);
        }
        "play.fill" => {
            let points = vec![at(0.2, 0.04), at(0.95, 0.5), at(0.2, 0.96)];
            p.add(egui::Shape::convex_polygon(points, c, Stroke::NONE));
        }
        "xmark" => {
            line(&[(0.1, 0.1), (0.9, 0.9)]);
            line(&[(0.9, 0.1), (0.1, 0.9)]);
        }
        "chevron.right" => line(&[(0.25, 0.08), (0.75, 0.5), (0.25, 0.92)]),
        "chevron.left" => line(&[(0.75, 0.08), (0.25, 0.5), (0.75, 0.92)]),
        "square.split.2x2.fill" | "square.grid.2x2.fill" => {
            for (x, y) in [(0.04, 0.04), (0.54, 0.04), (0.04, 0.54), (0.54, 0.54)] {
                cell(x, y, 0.42, 0.42);
            }
        }
        "rectangle" => {
            p.rect_stroke(r.shrink(s * 0.06), s * 0.08, thin, StrokeKind::Inside);
        }
        "rectangle.split.2x1" => {
            cell(0.04, 0.1, 0.42, 0.8);
            cell(0.54, 0.1, 0.42, 0.8);
        }
        "rectangle.split.1x2" => {
            cell(0.04, 0.1, 0.92, 0.36);
            cell(0.04, 0.54, 0.92, 0.36);
        }
        "magnifyingglass" => {
            p.circle_stroke(at(0.4, 0.4), s * 0.3, pen);
            line(&[(0.63, 0.63), (0.95, 0.95)]);
        }
        "power" => {
            arc(at(0.5, 0.55), 0.38, -50.0, 230.0, pen);
            line(&[(0.5, 0.02), (0.5, 0.5)]);
        }
        "server.rack" => {
            for y in [0.05, 0.38, 0.71] {
                cell(0.05, y, 0.9, 0.25);
            }
        }
        "cylinder.split.1x2.fill" => {
            for y in [0.05, 0.38, 0.71] {
                p.rect_filled(
                    Rect::from_min_size(at(0.12, y), vec2(0.76, 0.24) * s),
                    s * 0.12,
                    c,
                );
            }
        }
        "cpu" | "memorychip" => {
            cell(0.26, 0.26, 0.48, 0.48);
            for i in [0.36, 0.64] {
                p.line_segment([at(i, 0.0), at(i, 1.0)], thin);
                p.line_segment([at(0.0, i), at(1.0, i)], thin);
            }
        }
        "network" => {
            p.circle_stroke(at(0.5, 0.5), s * 0.45, thin);
            p.line_segment([at(0.05, 0.5), at(0.95, 0.5)], thin);
            p.line_segment([at(0.5, 0.05), at(0.5, 0.95)], thin);
            arc(at(0.0, 0.5), 0.62, -45.0, 45.0, thin);
            arc(at(1.0, 0.5), 0.62, 135.0, 225.0, thin);
        }
        "wifi" => {
            for radius in [0.35, 0.62, 0.9] {
                arc(at(0.5, 0.9), radius, 225.0, 315.0, pen);
            }
            p.circle_filled(at(0.5, 0.88), s * 0.09, c);
        }
        "cloud.fill" => {
            p.circle_filled(at(0.3, 0.6), s * 0.24, c);
            p.circle_filled(at(0.55, 0.42), s * 0.3, c);
            p.circle_filled(at(0.77, 0.62), s * 0.22, c);
            cell(0.28, 0.6, 0.5, 0.24);
        }
        "shield.fill" => {
            let points = [
                (0.5, 0.0),
                (0.92, 0.16),
                (0.86, 0.62),
                (0.5, 1.0),
                (0.14, 0.62),
                (0.08, 0.16),
            ];
            p.add(egui::Shape::convex_polygon(
                points.iter().map(|&(x, y)| at(x, y)).collect(),
                c,
                Stroke::NONE,
            ));
        }
        "flame.fill" => {
            let points = [
                (0.5, 0.0),
                (0.88, 0.55),
                (0.76, 0.9),
                (0.5, 1.0),
                (0.24, 0.9),
                (0.12, 0.55),
            ];
            p.add(egui::Shape::convex_polygon(
                points.iter().map(|&(x, y)| at(x, y)).collect(),
                c,
                Stroke::NONE,
            ));
        }
        "eye.fill" => {
            arc(at(0.5, 0.95), 0.64, 222.0, 318.0, pen);
            arc(at(0.5, 0.05), 0.64, 42.0, 138.0, pen);
            p.circle_filled(at(0.5, 0.5), s * 0.17, c);
        }
        "macwindow.on.rectangle" => {
            p.rect_stroke(r.shrink(s * 0.04), s * 0.08, thin, StrokeKind::Inside);
            cell(0.04, 0.04, 0.92, 0.24);
        }
        // Symbole choisi avec une autre version : un point plutôt qu'une icône vide.
        _ => {
            p.circle_filled(r.center(), s * 0.3, c);
        }
    }
}

pub fn kind(k: Kind) -> &'static str {
    match k {
        Kind::Ssh => "écran noir+🔑",
        Kind::Shell => "#chevron.right noir",
        Kind::Serial => "🔌",
        Kind::Rdp => "écran bleu+#square.grid.2x2.fill cyan",
        Kind::Vnc => "écran violet+#eye.fill orange",
        Kind::Telnet => "écran vert+🌐",
        Kind::Mosh => "écran cyan+📡",
        Kind::Ftp => "dossier+🌐",
        Kind::Sftp => "dossier+🔑",
        Kind::S3 => "🪣",
        Kind::Web => "🌍",
    }
}

/// Icône choisie, sinon celle du type. « type:rdp » : celle d'un autre type, après un import.
pub fn session(s: &Session) -> &str {
    if s.icon.is_empty() {
        return kind(s.kind);
    }
    match s.icon.strip_prefix("type:") {
        Some(name) => Kind::ALL
            .into_iter()
            .find(|k| serde_json::to_value(k).is_ok_and(|v| v == name))
            .map_or(kind(s.kind), kind),
        None => &s.icon,
    }
}

/// Icônes proposées pour une session.
pub const CHOICES: [(&str, &str); 56] = [
    ("Écran noir", "écran noir"),
    ("Écran bleu", "écran bleu"),
    ("Écran vert", "écran vert"),
    ("Écran rouge", "écran rouge"),
    ("Écran orange", "écran orange"),
    ("Écran violet", "écran violet"),
    ("Écran cyan", "écran cyan"),
    ("Écran jaune", "écran jaune"),
    ("Terminal", "#chevron.right noir"),
    ("Serveur", "#server.rack bleu"),
    ("Base de données", "#cylinder.split.1x2.fill violet"),
    ("Processeur", "#cpu vert"),
    ("Réseau", "#network cyan"),
    ("Wi-Fi", "#wifi bleu"),
    ("Cloud", "#cloud.fill cyan"),
    ("Pare-feu", "#flame.fill rouge"),
    ("Bouclier", "#shield.fill vert"),
    ("Cadenas", "🔒"),
    ("Clé", "🔑"),
    ("Globe", "🌐"),
    ("Terre", "🌍"),
    ("Antenne", "📡"),
    ("Prise", "🔌"),
    ("Disque", "💽"),
    ("Dossier", "dossier"),
    ("Armoire", "🗄️"),
    ("Seau", "🪣"),
    ("Paquet", "📦"),
    ("Conteneur", "🐳"),
    ("Manchot", "🐧"),
    ("Fenêtres", "#square.grid.2x2.fill bleu"),
    ("Portable", "💻"),
    ("Imprimante", "🖨️"),
    ("Téléphone", "📱"),
    ("Caméra", "📷"),
    ("Télévision", "📺"),
    ("Courriel", "📧"),
    ("Graphique", "📊"),
    ("Outils", "🧰"),
    ("Engrenage", "⚙️"),
    ("Laboratoire", "🧪"),
    ("Fusée", "🚀"),
    ("Insecte", "🐞"),
    ("Robot", "🤖"),
    ("Maison", "🏠"),
    ("Bureau", "🏢"),
    ("Usine", "🏭"),
    ("École", "🎓"),
    ("Étoile", "⭐"),
    ("Cœur", "❤️"),
    ("Drapeau", "🚩"),
    ("Attention", "⚠️"),
    ("Interdit", "⛔"),
    ("Validé", "✅"),
    ("Éclair", "⚡"),
    ("Couronne", "👑"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_icons() {
        let mut s = Session::default();
        assert_eq!(session(&s), kind(Kind::Ssh));
        s.icon = "type:rdp".into();
        assert_eq!(session(&s), kind(Kind::Rdp));
        s.icon = "🚀".into();
        assert_eq!(session(&s), "🚀");
    }
}
