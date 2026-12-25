import AppKit
import PasserelleCore
import SwiftTerm

final class TerminalPane: LocalProcessTerminalView {
    var onUserInput: ((ArraySlice<UInt8>) -> Void)?
    var onSaveOutput: () -> Void = {}
    var logFile: FileHandle?
    var preferredCursor = "", preferredScheme = ""
    var highlighting = true

    // Saisie de l'utilisateur : peut être répétée dans les autres volets.
    override func send(source: TerminalView, data: ArraySlice<UInt8>) {
        if let onUserInput { onUserInput(data) } else { process.send(data: data) }
    }

    // Réponses automatiques du terminal : jamais répétées ailleurs.
    override func send(source: Terminal, data: ArraySlice<UInt8>) { process.send(data: data) }

    /// SwiftTerm envoie SIGTERM puis oublie le processus : il resterait en zombie, ou en vie s'il ignore le signal.
    func end() {
        guard process.running else { return }
        let pid = process.shellPid
        terminate()
        guard pid > 0 else { return }
        DispatchQueue.global().async {
            var status: Int32 = 0
            for i in 0..<150 {
                if waitpid(pid, &status, WNOHANG) != 0 { return }
                if i == 100 { kill(pid, SIGKILL) }
                usleep(20_000)
            }
        }
    }

    override func dataReceived(slice: ArraySlice<UInt8>) {
        if let logFile {
            do { try logFile.write(contentsOf: Data(slice)) } catch {
                self.logFile = nil
                feed(text: "\r\n[Journal interrompu : \(error.localizedDescription)]\r\n")
            }
        }
        guard highlighting else { super.dataReceived(slice: slice); return }
        // Par morceaux plus courts que l'écran : chaque ligne est encore visible quand on la colore.
        let limit = max(1, getTerminal().rows - 1)
        var start = slice.startIndex, lines = 0
        for i in slice.indices where slice[i] == 10 {
            lines += 1
            if lines == limit { super.dataReceived(slice: slice[start...i]); highlight(); start = i + 1; lines = 0 }
        }
        if start < slice.endIndex { super.dataReceived(slice: slice[start...]); highlight() }
    }

    // Teintes moyennes, lisibles sur fond clair et sombre. Fixes : elles servent aussi à reconnaître ce qui a été coloré ici.
    // SwiftTerm ne laisse pas construire un attribut : on les lit dans un terminal auxiliaire. Couleur 0 : texte ordinaire.
    private static let tints: [UInt8: Attribute] = {
        let v = TerminalView(frame: NSRect(x: 0, y: 0, width: 400, height: 100))
        let codes: [(UInt8, String)] = [(0, "0"), (9, "38;2;224;82;77"), (10, "38;2;61;163;93"), (11, "38;2;201;139;31"), (12, "38;2;70;137;226"), (13, "38;2;177;103;214"), (14, "38;2;38;158;175")]
        v.feed(text: codes.map { "\u{1B}[0;\($0.1)mX" }.joined())
        return Dictionary(uniqueKeysWithValues: codes.enumerated().compactMap { i, c in v.getTerminal().getCharData(col: i, row: 0).map { (c.0, $0.attribute) } })
    }()
    /// Attributs qu'on peut recolorer. SwiftTerm en a deux pour le texte ordinaire : avant et après une remise à zéro.
    private static let plain = [tints[0] ?? .empty, TerminalView(frame: NSRect(x: 0, y: 0, width: 400, height: 100)).getTerminal().getCharData(col: 0, row: 0)?.attribute ?? .empty]
    private static let ours = Set(tints.values).union(plain)

    /// Colore les mots repérés dans les lignes visibles. Les couleurs choisies par le programme distant sont respectées.
    // shortcut: pas de coloration pour ce qui arrive pendant qu'on relit l'historique, à revoir si SwiftTerm publie la position de base du tampon.
    private func highlight() {
        let t = getTerminal()
        if t.isCurrentBufferAlternate { return }
        var changed = false
        let plain = Self.plain
        for y in 0..<t.rows {
            guard let line = t.getLine(row: y) else { continue }
            let n = line.getTrimmedLength()
            if n == 0 { continue }
            let cells = (0..<n).map { i -> UInt16 in
                let c = line[i]
                guard c.isSimpleRune, c.width > 0, let u = c.getCharacter().utf16.first, u > 0 else { return 32 }
                return u
            }
            var wanted = [UInt8](repeating: 0, count: n)
            for m in Highlighter.matches(cells) { for i in m.range where i < n { wanted[i] = m.color } }
            for i in 0..<n {
                var c = line[i]
                if wanted[i] == 0, plain.contains(c.attribute) { continue }
                guard let a = Self.tints[wanted[i]], c.attribute != a, Self.ours.contains(c.attribute) else { continue }
                c.attribute = a; line[i] = c; changed = true
            }
        }
        if changed { t.updateFullScreen(); needsDisplay = true }
    }

    override func paste(_ sender: Any) {
        let text = NSPasteboard.general.string(forType: .string) ?? ""
        let lines = text.trimmingCharacters(in: .newlines).split(omittingEmptySubsequences: false, whereSeparator: \.isNewline).count
        if lines > 1, !confirm("Coller \(lines) lignes dans le terminal ?", String(text.prefix(400)), action: "Coller") { return }
        super.paste(sender)
    }

    /// OSC 52 : une machine distante peut écrire dans le presse-papiers, jamais le lire.
    func restrictClipboard() {
        getTerminal().registerOscHandler(code: 52) { data in
            guard let i = data.firstIndex(of: UInt8(ascii: ";")),
                  let content = Data(base64Encoded: Data(data[(i + 1)...])),
                  let text = String(data: content, encoding: .utf8), !text.isEmpty else { return }
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(text, forType: .string)
        }
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        window?.makeFirstResponder(self)
        let m = NSMenu()
        // SwiftTerm refuse à la validation les actions qu'il ne connaît pas : l'état est fixé ici.
        m.autoenablesItems = false
        func add(_ title: String, _ icon: String, _ action: Selector, enabled: Bool = true) {
            let i = NSMenuItem(title: title, action: enabled ? action : nil, keyEquivalent: "")
            i.isEnabled = enabled; i.target = self; i.image = NSImage(systemSymbolName: icon, accessibilityDescription: nil); m.addItem(i)
        }
        add("Copier", "doc.on.doc", #selector(copyText), enabled: selectionActive)
        add("Coller", "doc.on.clipboard", #selector(pasteText))
        add("Tout sélectionner", "selection.pin.in.out", #selector(everything))
        m.addItem(.separator())
        add("Rechercher…", "magnifyingglass", #selector(search))
        add("Enregistrer la sortie…", "square.and.arrow.down", #selector(saveOutput))
        add("Réinitialiser le terminal", "arrow.counterclockwise", #selector(resetTerminal))
        return m
    }
    @objc private func copyText() { copy(self) }
    @objc private func pasteText() { paste(self) }
    @objc private func everything() { selectAll(nil) }
    @objc private func search() { let i = NSMenuItem(); i.tag = Int(NSFindPanelAction.showFindPanel.rawValue); performFindPanelAction(i) }
    @objc private func saveOutput() { onSaveOutput() }
    @objc private func resetTerminal() { getTerminal().resetToInitialState(); setNeedsDisplay(bounds) }
}

/// Jeu de couleurs : fond, texte et 16 couleurs ANSI. Sans fond, le thème clair ou sombre décide.
struct TerminalScheme: Identifiable {
    let name: String; var background: UInt32?, foreground: UInt32?; let ansi: [UInt32]
    var id: String { name }
    var palette: [SwiftTerm.Color] { ansi.map { SwiftTerm.Color(red8: UInt16($0 >> 16 & 255), green8: UInt16($0 >> 8 & 255), blue8: UInt16($0 & 255)) } }
    static func color(_ v: UInt32) -> NSColor { NSColor(srgbRed: CGFloat(v >> 16 & 255) / 255, green: CGFloat(v >> 8 & 255) / 255, blue: CGFloat(v & 255) / 255, alpha: 1) }

    static let all = [
        TerminalScheme(name: "Automatique", ansi: [0x2B2B2B, 0xD0453F, 0x3F9E4D, 0xB98A1C, 0x3C7FD6, 0xA658C4, 0x2A9AA8, 0xBFBFBF, 0x7A7A7A, 0xEE6A62, 0x5CC16B, 0xDDAE3A, 0x64A2F0, 0xC47FE0, 0x4DBFCD, 0xF2F2F2]),
        TerminalScheme(name: "Solarized sombre", background: 0x002B36, foreground: 0x839496, ansi: solarized),
        TerminalScheme(name: "Solarized clair", background: 0xFDF6E3, foreground: 0x657B83, ansi: solarized),
        TerminalScheme(name: "Dracula", background: 0x282A36, foreground: 0xF8F8F2, ansi: [0x21222C, 0xFF5555, 0x50FA7B, 0xF1FA8C, 0xBD93F9, 0xFF79C6, 0x8BE9FD, 0xF8F8F2, 0x6272A4, 0xFF6E6E, 0x69FF94, 0xFFFFA5, 0xD6ACFF, 0xFF92DF, 0xA4FFFF, 0xFFFFFF]),
        TerminalScheme(name: "Nord", background: 0x2E3440, foreground: 0xD8DEE9, ansi: [0x3B4252, 0xBF616A, 0xA3BE8C, 0xEBCB8B, 0x81A1C1, 0xB48EAD, 0x88C0D0, 0xE5E9F0, 0x4C566A, 0xBF616A, 0xA3BE8C, 0xEBCB8B, 0x81A1C1, 0xB48EAD, 0x8FBCBB, 0xECEFF4]),
        TerminalScheme(name: "Gruvbox", background: 0x282828, foreground: 0xEBDBB2, ansi: [0x282828, 0xCC241D, 0x98971A, 0xD79921, 0x458588, 0xB16286, 0x689D6A, 0xA89984, 0x928374, 0xFB4934, 0xB8BB26, 0xFABD2F, 0x83A598, 0xD3869B, 0x8EC07C, 0xEBDBB2]),
        TerminalScheme(name: "Noir et vert", background: 0x000000, foreground: 0x33E05A, ansi: [0x000000, 0xD0453F, 0x3F9E4D, 0xB98A1C, 0x3C7FD6, 0xA658C4, 0x2A9AA8, 0xBFBFBF, 0x7A7A7A, 0xEE6A62, 0x5CC16B, 0xDDAE3A, 0x64A2F0, 0xC47FE0, 0x4DBFCD, 0xF2F2F2]),
    ]
    private static let solarized: [UInt32] = [0x073642, 0xDC322F, 0x859900, 0xB58900, 0x268BD2, 0xD33682, 0x2AA198, 0xEEE8D5, 0x002B36, 0xCB4B16, 0x586E75, 0x657B83, 0x839496, 0x6C71C4, 0x93A1A1, 0xFDF6E3]
}
