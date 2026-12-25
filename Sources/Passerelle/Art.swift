import AppKit
import PasserelleCore
import SwiftUI

/// Icônes en couleur de Passerelle, composées ici à partir des emoji et symboles de macOS. Aucune image d'un autre logiciel.
/// Notation : « 🖥️ » un emoji ; « 🖥️+🔑 » avec un second, plus petit, en bas à droite ; « #symbole couleur » une pastille ;
/// « écran couleur » et « dossier » sont dessinés ici, lisibles sur fond clair comme sombre.
@MainActor enum Art {
    private static var cache: [String: NSImage] = [:]
    static func image(_ spec: String, _ size: CGFloat) -> NSImage {
        let key = "\(spec)|\(size)"
        if let i = cache[key] { return i }
        let i = NSImage(size: NSSize(width: size, height: size), flipped: false) { r in
            let parts = spec.split(separator: "+").map(String.init)
            if parts.count == 2 {
                draw(parts[0], NSRect(x: 0, y: size * 0.12, width: size * 0.88, height: size * 0.88))
                draw(parts[1], NSRect(x: size * 0.44, y: 0, width: size * 0.56, height: size * 0.56))
            } else { draw(spec, r) }
            return true
        }
        cache[key] = i; return i
    }
    private static let colors: [String: NSColor] = ["bleu": .systemBlue, "rouge": .systemRed, "vert": .systemGreen, "orange": .systemOrange, "violet": .systemIndigo, "gris": .systemGray, "noir": NSColor(white: 0.16, alpha: 1), "cyan": .systemTeal, "jaune": .systemYellow]
    private static func draw(_ s: String, _ r: NSRect) {
        if s == "dossier" { return folder(r) }
        if s.hasPrefix("écran ") { return screen(r, colors[String(s.dropFirst(6))] ?? .systemBlue) }
        guard s.hasPrefix("#") else {
            // Un emoji déborde un peu de sa taille de police : 0,8 tient dans le carré.
            let a = NSAttributedString(string: s, attributes: [.font: NSFont(name: "Apple Color Emoji", size: r.width * 0.8) ?? .systemFont(ofSize: r.width * 0.8)]), m = a.size()
            a.draw(at: NSPoint(x: r.midX - m.width / 2, y: r.midY - m.height / 2)); return
        }
        let p = s.dropFirst().split(separator: " ").map(String.init), color = colors[p.last ?? ""] ?? .systemBlue, box = r.insetBy(dx: r.width * 0.06, dy: r.width * 0.06)
        let shape = NSBezierPath(roundedRect: box, xRadius: box.width * 0.24, yRadius: box.width * 0.24)
        NSGradient(starting: color.blended(withFraction: 0.35, of: .white) ?? color, ending: color.blended(withFraction: 0.18, of: .black) ?? color)?.draw(in: shape, angle: -90)
        NSColor.black.withAlphaComponent(0.25).setStroke(); shape.lineWidth = max(0.5, box.width * 0.02); shape.stroke()
        let c = NSImage.SymbolConfiguration(pointSize: box.width * 0.52, weight: .bold).applying(.init(paletteColors: [.white]))
        if let i = NSImage(systemSymbolName: p[0], accessibilityDescription: nil)?.withSymbolConfiguration(c) {
            i.draw(in: NSRect(x: box.midX - i.size.width / 2, y: box.midY - i.size.height / 2, width: i.size.width, height: i.size.height))
        }
    }

    private static func fill(_ p: NSBezierPath, _ c: NSColor, _ w: CGFloat) {
        NSGradient(starting: c.blended(withFraction: 0.4, of: .white) ?? c, ending: c.blended(withFraction: 0.12, of: .black) ?? c)?.draw(in: p, angle: -90)
        (c.blended(withFraction: 0.45, of: .black) ?? c).setStroke(); p.lineWidth = max(0.5, w * 0.025); p.stroke()
    }
    private static func round(_ r: NSRect, _ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat, _ radius: CGFloat) -> NSBezierPath {
        NSBezierPath(roundedRect: NSRect(x: r.minX + x * r.width, y: r.minY + y * r.height, width: w * r.width, height: h * r.height), xRadius: radius * r.width, yRadius: radius * r.width)
    }
    private static func screen(_ r: NSRect, _ c: NSColor) {
        let frame = NSColor(white: 0.8, alpha: 1)
        fill(round(r, 0.42, 0.14, 0.16, 0.16, 0), frame, r.width); fill(round(r, 0.26, 0.08, 0.48, 0.09, 0.04), frame, r.width)
        fill(round(r, 0.05, 0.26, 0.9, 0.66, 0.08), frame, r.width); fill(round(r, 0.13, 0.34, 0.74, 0.5, 0.03), c, r.width)
    }
    private static func folder(_ r: NSRect) {
        let back = NSColor(red: 0.93, green: 0.66, blue: 0.13, alpha: 1), front = NSColor(red: 1, green: 0.8, blue: 0.27, alpha: 1)
        fill(round(r, 0.07, 0.5, 0.42, 0.36, 0.06), back, r.width); fill(round(r, 0.07, 0.14, 0.86, 0.62, 0.06), back, r.width); fill(round(r, 0.07, 0.14, 0.86, 0.52, 0.06), front, r.width)
    }

    static func file(_ f: RemoteFile) -> String {
        if f.isDirectory { return "dossier" }
        if f.isLink { return "📄+🔗" }
        return switch (f.name as NSString).pathExtension.lowercased() {
        case "png", "jpg", "jpeg", "gif", "webp", "svg", "heic", "bmp", "tiff", "ico": "🖼️"
        case "mp3", "wav", "flac", "ogg", "m4a", "aac": "🎵"
        case "mp4", "mkv", "avi", "mov", "webm": "🎬"
        case "zip", "gz", "tgz", "xz", "bz2", "zst", "7z", "rar", "tar", "deb", "rpm", "dmg", "iso", "jar": "📦"
        case "pdf", "doc", "docx", "odt", "rtf": "📕"
        case "csv", "xls", "xlsx", "ods": "📊"
        case "log": "📜"
        case "conf", "cfg", "ini", "yml", "yaml", "toml", "json", "xml", "env", "service": "📄+⚙️"
        case "sh", "bash", "zsh", "py", "rb", "pl", "js", "ts", "php", "c", "h", "cpp", "go", "rs", "swift", "java", "ps1", "bat": "📄+⚡"
        case "key", "pem", "crt", "cer", "pub", "p12", "pfx": "🔐"
        case "sql", "db", "sqlite": "🗃️"
        default: f.mode.hasPrefix("-") && f.mode.dropFirst(3).first == "x" ? "📄+⚡" : "📄"
        }
    }
}

/// Icône décorative : le texte voisin ou l'étiquette du bouton la décrit déjà.
struct Icon: View {
    let spec: String, size: CGFloat
    init(_ spec: String, _ size: CGFloat = 16) { self.spec = spec; self.size = size }
    var body: some View { Image(nsImage: Art.image(spec, size)).accessibilityHidden(true) }
}
extension Button where Label == SwiftUI.Label<Text, Icon> {
    init(_ title: String, art: String, action: @escaping () -> Void) { self.init(action: action) { SwiftUI.Label { Text(title) } icon: { Icon(art) } } }
}

extension SessionKind {
    var art: String {
        switch self { case .ssh: "écran noir+🔑"; case .shell: "#chevron.right noir"; case .serial: "🔌"; case .rdp: "écran bleu+#square.grid.2x2.fill cyan"; case .vnc: "écran violet+#eye.fill orange"
        case .telnet: "écran vert+🌐"; case .mosh: "écran cyan+📡"; case .ftp: "dossier+🌐"; case .sftp: "dossier+🔑"; case .s3: "🪣"; case .web: "🌍" }
    }
}

extension Session {
    /// Icône choisie, sinon celle du type. « type:rdp » : celle d'un autre type (import).
    var art: String { icon.isEmpty ? kind.art : icon.hasPrefix("type:") ? SessionKind(rawValue: String(icon.dropFirst(5)))?.art ?? kind.art : icon }
}

extension Art {
    /// Icônes proposées pour une session : nom lu par VoiceOver, puis dessin.
    static let choices: [(name: String, spec: String)] = [
        ("Écran noir", "écran noir"), ("Écran bleu", "écran bleu"), ("Écran vert", "écran vert"), ("Écran rouge", "écran rouge"), ("Écran orange", "écran orange"), ("Écran violet", "écran violet"), ("Écran cyan", "écran cyan"), ("Écran jaune", "écran jaune"),
        ("Terminal", "#chevron.right noir"), ("Serveur", "#server.rack bleu"), ("Base de données", "#cylinder.split.1x2.fill violet"), ("Processeur", "#cpu vert"), ("Réseau", "#network cyan"), ("Wi-Fi", "#wifi bleu"), ("Cloud", "#cloud.fill cyan"), ("Pare-feu", "#flame.fill rouge"),
        ("Bouclier", "#shield.fill vert"), ("Cadenas", "🔒"), ("Clé", "🔑"), ("Globe", "🌐"), ("Terre", "🌍"), ("Antenne", "📡"), ("Prise", "🔌"), ("Disque", "💽"),
        ("Dossier", "dossier"), ("Armoire", "🗄️"), ("Seau", "🪣"), ("Paquet", "📦"), ("Conteneur", "🐳"), ("Manchot", "🐧"), ("Fenêtres", "#square.grid.2x2.fill bleu"), ("Portable", "💻"),
        ("Imprimante", "🖨️"), ("Téléphone", "📱"), ("Caméra", "📷"), ("Télévision", "📺"), ("Courriel", "📧"), ("Graphique", "📊"), ("Outils", "🧰"), ("Engrenage", "⚙️"),
        ("Laboratoire", "🧪"), ("Fusée", "🚀"), ("Insecte", "🐞"), ("Robot", "🤖"), ("Maison", "🏠"), ("Bureau", "🏢"), ("Usine", "🏭"), ("École", "🎓"),
        ("Étoile", "⭐"), ("Cœur", "❤️"), ("Drapeau", "🚩"), ("Attention", "⚠️"), ("Interdit", "⛔"), ("Validé", "✅"), ("Éclair", "⚡"), ("Couronne", "👑"),
    ]
}

/// Choix de l'icône d'une session, dans l'onglet Signet.
struct IconPicker: View {
    @Binding var session: Session
    var label = "Icône de la session"
    @State private var open = false
    var body: some View {
        LabeledContent(label) {
            Button { open = true } label: { HStack(spacing: 8) { Icon(session.art, 24); Text("Changer…") }.padding(.vertical, 2) }
                .accessibilityLabel("Changer l'icône de la session").accessibilityValue(current)
                .popover(isPresented: $open, arrowEdge: .bottom) {
                    VStack(spacing: 12) {
                        LazyVGrid(columns: Array(repeating: GridItem(.fixed(40), spacing: 4), count: 8), spacing: 4) {
                            ForEach(Art.choices, id: \.spec) { c in
                                Button { session.icon = c.spec; open = false } label: { Icon(c.spec, 28).frame(width: 40, height: 40).contentShape(Rectangle()) }
                                    .buttonStyle(RibbonStyle(on: session.icon == c.spec)).help(c.name).accessibilityLabel(c.name).accessibilityAddTraits(session.icon == c.spec ? .isSelected : [])
                            }
                        }
                        Button { session.icon = ""; open = false } label: { HStack { Icon(session.kind.art, 18); Text("Icône par défaut (\(session.kind.label))") } }.disabled(session.icon.isEmpty)
                    }.padding(14)
                }
        }
    }
    private var current: String { session.icon.isEmpty ? "Par défaut" : Art.choices.first { $0.spec == session.icon }?.name ?? "Personnalisée" }
}
