import PasserelleCore
import SwiftUI

/// ⌘K : quelques lettres pour ouvrir une session, un onglet, un outil ou une macro.
struct PaletteView: View {
    let model: AppModel
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings
    @State private var text = ""
    @State private var index = 0
    @FocusState private var focused: Bool

    private struct Item: Identifiable { let id: String, icon: String, title: String, detail: String, run: () -> Void }

    private var all: [Item] {
        let tabs = model.tabs.filter { !model.detached.contains($0.id) }.map { t in Item(id: t.id.uuidString, icon: t.art, title: t.title, detail: "Onglet ouvert") { model.show(t.id) } }
        let recent = Dictionary(uniqueKeysWithValues: model.recent.enumerated().map { ($1, $0) })
        let sessions = model.sessions.sorted { (recent[$0.id] ?? 99, $0.title) < (recent[$1.id] ?? 99, $1.title) }
            .map { s in Item(id: s.id.uuidString, icon: s.art, title: s.title, detail: [s.kind.label, s.host, s.folder].filter { !$0.isEmpty }.joined(separator: " · ")) { model.open(s) } }
        let macros = model.current?.isTerminal == true ? model.macros.map { m in Item(id: m.id.uuidString, icon: "▶️", title: m.name, detail: "Macro") { model.play(m) } } : []
        let tools = Tool.all.map { t in Item(id: "outil " + t.name, icon: t.icon, title: t.name, detail: "Outil") { model.openShell(t.command, name: t.name) } }
        func action(_ title: String, _ icon: String, _ run: @escaping () -> Void) -> Item { Item(id: "action " + title, icon: icon, title: title, detail: "Commande", run: run) }
        return tabs + sessions + macros + [
            action("Nouvelle session", "écran bleu+#plus vert") { model.editing = Session() },
            action("Nouveau terminal", "#chevron.right noir") { model.openShell() },
            action("Outils réseau : ping, traceroute, DNS, ports", "📶") { openNetwork(model, openWindow) },
            action("Tunnels SSH", "🚇") { model.showTunnels = true },
            action("Affichage graphique distant (X11)", "#macwindow.on.rectangle noir") { model.showX11 = true },
            action("Serveur web (HTTP)", "🌍") { model.serve(.http) }, action("Serveur TFTP", "📡") { model.serve(.tftp) },
            action("Exporter les sessions", "📦") { model.exportSessions(model.sessions) },
            action("Réglages", "⚙️") { openSettings() },
        ] + tools
    }
    private var shown: [Item] {
        if text.isEmpty { return Array(all.prefix(50)) }
        // À note égale, l'ordre de départ est gardé : les onglets et les sessions récentes d'abord.
        let scored = all.enumerated().compactMap { i, x in Fuzzy.score(text, x.title + " " + x.detail).map { (i, $0, x) } }
        return scored.sorted { ($1.1, $0.0) < ($0.1, $1.0) }.prefix(50).map(\.2)
    }

    var body: some View {
        let list = shown
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary).accessibilityHidden(true)
                TextField("Session, onglet, outil ou macro…", text: $text).textFieldStyle(.plain).font(.system(size: 18)).focused($focused)
                    .onSubmit { run(list) }
                    .onKeyPress(.downArrow) { index = min(index + 1, max(list.count - 1, 0)); return .handled }
                    .onKeyPress(.upArrow) { index = max(index - 1, 0); return .handled }
                    .onKeyPress(.escape) { dismiss(); return .handled }
            }.padding(14)
            Divider()
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(spacing: 2) {
                        ForEach(Array(list.enumerated()), id: \.element.id) { i, x in
                            Button { index = i; run(list) } label: {
                                HStack(spacing: 10) {
                                    Icon(x.icon, 22)
                                    Text(x.title).lineLimit(1)
                                    Spacer()
                                    Text(x.detail).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                                }.padding(.horizontal, 10).padding(.vertical, 6).contentShape(Rectangle())
                                    .background(i == index ? Color.accentColor.opacity(0.25) : .clear, in: RoundedRectangle(cornerRadius: 8))
                            }.buttonStyle(.plain).accessibilityAddTraits(i == index ? .isSelected : [])
                        }
                        if list.isEmpty { Text("Aucun résultat").foregroundStyle(.secondary).padding(20) }
                    }.padding(8)
                }.onChange(of: index) { if list.indices.contains(index) { proxy.scrollTo(list[index].id) } }
            }.frame(height: 330)
        }.frame(width: 560)
        .onAppear { focused = true }
        .onChange(of: text) { index = 0 }
    }
    private func run(_ list: [Item]) {
        guard list.indices.contains(index) else { return }
        dismiss()
        // La feuille doit être partie avant d'en ouvrir une autre.
        let action = list[index].run; Task { try? await Task.sleep(for: .milliseconds(250)); action() }
    }
}
