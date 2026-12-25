import PasserelleCore
import enum SwiftTerm.CursorStyle
import SwiftUI
import WebKit

struct Panes: View {
    let model: AppModel
    var body: some View {
        let tabs = model.panes.compactMap { id in model.tabs.first { $0.id == id } }
        // Recréer le conteneur répartit les volets à parts égales.
        // shortcut: un séparateur déplacé à la main revient au centre au changement d'onglet, mémoriser sa position si cela gêne.
        VStack(spacing: 0) {
            if model.broadcast {
                HStack {
                    Icon("🔱")
                    Text("Mode MultiExec : la saisie part vers \(tabs.filter { $0.isTerminal && $0.running }.count) terminaux")
                    Spacer()
                    Button("Collage multiple") { model.pasteEverywhere() }
                    Button("Quitter le mode MultiExec") { model.broadcast = false }
                }.font(.system(size: 12)).controlSize(.small).padding(.horizontal, 10).frame(height: 28).background(Color.orange.opacity(0.18))
            }
            content(tabs).id(tabs.map(\.id))
        }
    }
    @ViewBuilder private func content(_ tabs: [Tab]) -> some View {
        if model.layout == .rows { VSplitView { ForEach(tabs) { pane($0) } } }
        else if tabs.count <= 2 { HSplitView { ForEach(tabs) { pane($0) } } }
        else { VSplitView { HSplitView { ForEach(tabs[..<2]) { pane($0) } }; HSplitView { ForEach(tabs[2...]) { pane($0) } } } }
    }
    private func pane(_ t: Tab) -> some View {
        PaneView(model: model, tab: t).frame(minWidth: 160, maxWidth: .infinity, minHeight: 100, maxHeight: .infinity)
    }
}

struct PaneView: View {
    let model: AppModel
    let tab: Tab
    var body: some View {
        VStack(spacing: 0) {
            if let l = tab.localFiles, let f = tab.files { DualFiles(local: l, remote: f, tab: tab) }
            else if let web = tab.web { WebPane(view: web) { model.focused = tab.id } }
            else if let desktop = tab.desktop {
                ViewHost(view: desktop.view) { model.focused = tab.id }.background(.black).overlay {
                    switch desktop.state {
                    case .connecting: ProgressView("Connexion à \(tab.session.host)…").padding(20).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 10))
                    case .reconnecting: ProgressView("Connexion perdue. Reconnexion…").padding(20).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 10))
                    case .ended(let why):
                        VStack(spacing: 12) {
                            Text("Session \(tab.session.kind.label) terminée").font(.headline)
                            if let why { Text(why).foregroundStyle(.secondary).multilineTextAlignment(.center).textSelection(.enabled).frame(maxWidth: 420) }
                            Button("Reconnecter") { tab.start(); model.focus(tab.id) }.keyboardShortcut("r")
                        }.padding(24).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 10))
                    case .connected: EmptyView()
                    }
                }
            } else {
                TerminalHost(pane: tab.pane) { model.focused = tab.id }
                if !tab.running {
                    HStack {
                        Text("Session terminée").foregroundStyle(.secondary)
                        Spacer()
                        Button("Reconnecter") { tab.start(); model.focus(tab.id) }.keyboardShortcut("r")
                    }.padding(8).background(.bar)
                }
            }
            if model.panes.count > 1, model.panes.contains(tab.id) {
                HStack(spacing: 5) {
                    Icon(tab.art, 14)
                    Text(tab.title).fontWeight(model.focused == tab.id ? .semibold : .regular).lineLimit(1)
                }.font(.system(size: 11)).frame(maxWidth: .infinity).frame(height: 20).background(tabColor(tab.color)?.opacity(0.3) ?? Color.primary.opacity(0.06))
            }
        }
        .border(model.broadcast && tab.isTerminal ? Color.orange : model.focused == tab.id && model.panes.count > 1 ? Color.accentColor : .clear, width: 2)
        .task(id: tab.id) { await tab.monitor() }
    }
}

struct WebPane: View {
    let view: WKWebView
    let onFocus: () -> Void
    @State private var address = ""
    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Button("Page précédente", systemImage: "chevron.left") { view.goBack() }
                Button("Page suivante", systemImage: "chevron.right") { view.goForward() }
                Button("Recharger", systemImage: "arrow.clockwise") { view.reload() }
                TextField("Adresse", text: $address).textFieldStyle(.roundedBorder).onSubmit {
                    var s = Session(); s.kind = .web; s.host = address
                    do { view.load(URLRequest(url: try s.webURL())) } catch { AppModel.shared.error = error.localizedDescription }
                }
            }.labelStyle(.iconOnly).buttonStyle(.borderless).padding(6)
            ViewHost(view: view, onFocus: onFocus)
        }.onReceive(view.publisher(for: \.url)) { address = $0?.absoluteString ?? address }
    }
}

struct TerminalHost: View {
    let pane: TerminalPane
    let onFocus: () -> Void
    @AppStorage("fontSize") private var fontSize = 13.0
    @AppStorage("fontName") private var fontName = ""
    @AppStorage("cursor") private var cursor = "block"
    @AppStorage("optionMeta") private var optionMeta = false
    @AppStorage("scheme") private var schemeName = "Automatique"
    @AppStorage("highlight") private var highlight = true
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        ViewHost(view: pane, onFocus: onFocus) {
            let font = NSFont(name: fontName, size: fontSize) ?? .monospacedSystemFont(ofSize: fontSize, weight: .regular)
            if pane.font != font { pane.font = font }
            pane.optionAsMetaKey = optionMeta
            let style: CursorStyle = cursor == "bar" ? .blinkBar : cursor == "underline" ? .blinkUnderline : .blinkBlock
            if pane.preferredCursor != cursor { pane.preferredCursor = cursor; pane.getTerminal().setCursorStyle(style) }
            pane.highlighting = highlight
            let colors = TerminalScheme.all.first { $0.name == schemeName } ?? TerminalScheme.all[0], dark = scheme == .dark
            if pane.preferredScheme != colors.name { pane.preferredScheme = colors.name; pane.installColors(colors.palette) }
            pane.nativeBackgroundColor = colors.background.map(TerminalScheme.color) ?? NSColor(white: dark ? 0.12 : 0.99, alpha: 1)
            pane.nativeForegroundColor = colors.foreground.map(TerminalScheme.color) ?? NSColor(white: dark ? 0.92 : 0.12, alpha: 1)
        }
    }
}

/// Affiche une vue AppKit qui survit aux changements d'onglet.
struct ViewHost: NSViewRepresentable {
    let view: NSView
    let onFocus: () -> Void
    var update: () -> Void = {}

    func makeCoordinator() -> Coordinator { Coordinator() }
    func makeNSView(context: Context) -> Box {
        let box = Box(); box.clipsToBounds = true; box.wantsLayer = true
        // SwiftTerm ne permet pas de surcharger becomeFirstResponder : on observe le clic.
        context.coordinator.monitor = NSEvent.addLocalMonitorForEvents(matching: .leftMouseDown) { [weak view] e in
            if let view, e.window === view.window, view.bounds.contains(view.convert(e.locationInWindow, from: nil)) { onFocus() }
            return e
        }
        return box
    }
    func updateNSView(_ box: Box, context: Context) {
        // Une seule prise par conteneur : sinon l'ancien, mis à jour avant de disparaître, reprend la vue au nouveau.
        if box.shown !== view { box.shown = view; box.subviews.forEach { $0.removeFromSuperview() }; box.addSubview(view); }
        update(); box.needsLayout = true   // le thème a pu changer le fond
    }
    static func dismantleNSView(_ box: Box, coordinator: Coordinator) {
        if let m = coordinator.monitor { NSEvent.removeMonitor(m) }
    }
    final class Coordinator { var monitor: Any? }
    /// Ne transmet jamais une taille nulle : le programme distant verrait un terminal de 0 colonne.
    final class Box: NSView {
        weak var shown: NSView?
        private var next = 0.0, waiting = false
        // Depuis le haut : pendant l'attente, le texte reste en place.
        override var isFlipped: Bool { true }
        override func layout() {
            super.layout()
            guard bounds.width > 40, bounds.height > 40, let v = subviews.first else { return }
            guard let pane = v as? TerminalPane else { if v.frame != bounds { v.frame = bounds }; return }
            layer?.backgroundColor = pane.nativeBackgroundColor.cgColor
            // Marge : les coins arrondis ne mordent pas sur le texte.
            let target = NSRect(x: 8, y: 6, width: bounds.width - 8, height: bounds.height - 12)
            guard v.frame != target else { return }
            guard v.frame.width > 40 else { v.frame = target; return }
            // Changer la taille d'un terminal remet en page tout son historique : trop long pour chaque image d'une animation.
            // On y consacre un quart du temps au plus ; la dernière taille est toujours appliquée.
            let begin = CACurrentMediaTime()
            guard begin >= next else {
                if !waiting { waiting = true; DispatchQueue.main.asyncAfter(deadline: .now() + (next - begin)) { [weak self] in self?.waiting = false; self?.needsLayout = true } }
                return
            }
            v.frame = target
            let end = CACurrentMediaTime(); next = end + min(3 * (end - begin), 0.25)
        }
    }
}

struct MonitoringBar: View {
    let tab: Tab
    @AppStorage("monitoring") private var on = true
    var body: some View {
        HStack(spacing: 0) {
            if let s = tab.stats, on {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 0) {
                        item("écran bleu", s.values["host"], "Machine")
                        item("#cpu vert", s.cpu.map { $0.formatted(.percent.precision(.fractionLength(0))) } ?? s.values["load"].map { "charge \($0)" }, "Processeur")
                        item("#memorychip violet", s.memoryUsed.flatMap { u in s.memoryTotal.map { "\(size(u)) / \(size($0))" } }, "Mémoire")
                        item("#arrow.up orange", s.up.map { size($0) + "/s" }, "Réseau, envoi")
                        item("#arrow.down cyan", s.down.map { size($0) + "/s" }, "Réseau, réception")
                        item("⚙️", s.values["procs"], "Processus")
                        item("📄", s.values["fds"], "Fichiers ouverts")
                        item("⏱️", s.values["up"], "Durée de fonctionnement")
                        item("👥", s.values["users"], "Utilisateurs connectés")
                        item("💽", s.values["disk"].map { "/ : \($0)" }, "Disque")
                    }
                }
            } else {
                Text(on ? (tab.running ? "Surveillance distante : en attente de la connexion…" : "Session terminée") : "Surveillance distante désactivée").foregroundStyle(.secondary).padding(.horizontal, 8)
                Spacer()
            }
            Toggle("Surveillance distante", systemImage: "chart.xyaxis.line", isOn: $on).toggleStyle(.button).buttonStyle(.borderless).labelStyle(.iconOnly)
                .help("Surveillance distante").padding(.horizontal, 6)
        }
        .font(.system(size: 11)).monospacedDigit().frame(height: 28)
    }
    private func size(_ v: Double) -> String { Int64(v).formatted(.byteCount(style: .memory)) }
    @ViewBuilder private func item(_ icon: String, _ text: String?, _ label: String) -> some View {
        if let text {
            HStack(spacing: 4) { Icon(icon, 15); Text(text) }.padding(.horizontal, 8).help(label)
                .accessibilityElement(children: .ignore).accessibilityLabel("\(label) : \(text)")
            Divider().frame(height: 14)
        }
    }
}
