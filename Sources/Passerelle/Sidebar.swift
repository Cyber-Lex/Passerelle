import PasserelleCore
import SwiftUI

enum SideTab: String, CaseIterable, Identifiable {
    case sessions = "Sessions", tools = "Outils", macros = "Macros", files = "Sftp"
    var id: String { rawValue }
    var icon: String { switch self { case .sessions: "⭐"; case .tools: "🧰"; case .macros: "🎬"; case .files: "dossier+🌐" } }
}

/// Onglets verticaux au bord gauche. Un clic sur l'onglet actif replie le panneau.
struct SideRail: View {
    @Binding var section: SideTab
    @Binding var open: Bool
    var body: some View {
        VStack(spacing: 2) {
            Button { open.toggle() } label: { Image(systemName: open ? "chevron.left.2" : "chevron.right.2").frame(width: 28, height: 26).contentShape(Rectangle()) }
                .buttonStyle(.plain).foregroundStyle(.secondary).help("Afficher ou masquer la barre latérale").accessibilityLabel("Barre latérale")
            ForEach(SideTab.allCases) { t in
                let active = open && section == t
                Button { if active { open = false } else { section = t; open = true } } label: {
                    HStack(spacing: 5) {
                        Text(t.rawValue).font(.system(size: 12))
                        Icon(t.icon).rotationEffect(.degrees(90))
                    }
                    .fixedSize().rotationEffect(.degrees(-90)).frame(width: 28, height: 92).contentShape(Rectangle())
                    .background(active ? Color.accentColor.opacity(0.22) : .clear, in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                }.buttonStyle(RibbonStyle()).accessibilityLabel(t.rawValue).accessibilityAddTraits(active ? .isSelected : [])
            }
            Spacer()
        }.frame(width: 40).padding(.top, 4)
    }
}

struct Sidebar: View {
    @Bindable var model: AppModel
    let section: SideTab
    @Environment(\.openWindow) private var openWindow
    var body: some View {
        switch section {
        case .sessions: SessionTree(model: model)
        case .tools:
            List {
                Button { model.showTunnels = true } label: { Label { Text("Tunnels SSH") } icon: { Icon("🚇") } }
                Button { openNetwork(model, openWindow) } label: { Label { Text("Outils réseau") } icon: { Icon("📶") } }
                Button { model.showX11 = true } label: { Label { Text("Affichage distant (X11)") } icon: { Icon("#macwindow.on.rectangle noir") } }
                ForEach(Tool.all) { t in Button { model.openShell(t.command, name: t.name) } label: { Label { Text(t.name) } icon: { Icon(t.icon) } } }
                ServerButtons(model: model)
            }.buttonStyle(.plain).listStyle(.sidebar).scrollContentBackground(.hidden)
        case .macros: MacrosPanel(model: model)
        case .files:
            if let t = model.current, let f = t.sideFiles { FilesPanel(model: f, tab: t).id(ObjectIdentifier(f)) }
            else {
                ContentUnavailableView("Pas de fichiers distants", systemImage: "folder", description: Text("Ils apparaissent dès que la session SSH de l'onglet actif est connectée."))
                    .frame(maxHeight: .infinity)
            }
        }
    }
}

struct SessionTree: View {
    @Bindable var model: AppModel
    @State private var search = ""
    @State private var selection = Set<Session.ID>()
    @State private var moving = Set<Session.ID>()       // « Nouveau dossier… » demandé pour ces sessions
    @State private var folder = ""
    @Environment(\.openWindow) private var openWindow

    private struct Folder: Identifiable { let id: String, name: String; var folders: [Folder] = []; var sessions: [Session] = [] }
    private func tree(_ all: [Session], _ path: String, _ name: String) -> Folder {
        let prefix = path.isEmpty ? "" : path + "/"
        let names = Set(all.map(\.folder).filter { $0.hasPrefix(prefix) && $0 != path && !$0.isEmpty }.map { String($0.dropFirst(prefix.count).prefix { $0 != "/" }) }.filter { !$0.isEmpty })
        return Folder(id: path, name: name, folders: names.sorted { $0.localizedStandardCompare($1) == .orderedAscending }.map { tree(all, prefix + $0, $0) },
                      sessions: all.filter { $0.folder == path }.sorted { $0.title.localizedStandardCompare($1.title) == .orderedAscending })
    }

    var body: some View {
        VStack(spacing: 0) {
            List(selection: $selection) {
                FolderRow(folder: tree(search.isEmpty ? model.sessions : model.sessions.filter { $0.matches(search) }, "", "Sessions utilisateur"), drop: drop)
            }
            .listStyle(.sidebar).scrollContentBackground(.hidden)
            .contextMenu(forSelectionType: Session.ID.self) { ids in
                let list = model.sessions.filter { ids.contains($0.id) }
                if list.count > 1 {
                    Button("Ouvrir les \(list.count) sessions") { list.forEach(model.open) }
                    Button("Modifier les \(list.count) sessions…") { model.editingMany = list }
                    folders(ids)
                    Button("Exporter ces sessions…") { model.exportSessions(list) }
                    Divider()
                    Button("Supprimer les \(list.count) sessions…", role: .destructive) { model.delete(list) }
                } else if let s = list.first {
                    Button("Exécuter") { model.open(s) }
                    Button("Modifier la session…") { model.editing = s }
                    Button("Dupliquer la session") {
                        var c = s; c.id = UUID(); c.name = s.title + " (copie)"; c.savedPassword = false; model.save(c)
                    }
                    folders(ids)
                    if !s.host.isEmpty, s.kind != .web { Button("Tester le réseau…") { openNetwork(model, openWindow, host: s.host) } }
                    Divider()
                    Button("Supprimer la session…", role: .destructive) { model.delete([s]) }
                } else { Button("Nouvelle session…") { model.editing = Session() } }
            } primaryAction: { ids in model.sessions.filter { ids.contains($0.id) }.forEach(model.open) }
            Field(icon: "line.3.horizontal.decrease", prompt: "Filtrer les sessions", text: $search).padding(8)
        }
        .alert("Nouveau dossier", isPresented: Binding(get: { !moving.isEmpty }, set: { if !$0 { moving = [] } })) {
            TextField("Nom", text: $folder)
            Button("Déplacer") { model.move(moving, to: folder) }
            Button("Annuler", role: .cancel) {}
        } message: { Text("« Production/Web » crée un dossier dans un autre.") }
    }
    @ViewBuilder private func folders(_ ids: Set<Session.ID>) -> some View {
        Menu("Déplacer vers") {
            Button("Sessions utilisateur") { model.move(ids, to: "") }
            ForEach(Set(model.sessions.map(\.folder)).filter { !$0.isEmpty }.sorted(), id: \.self) { f in Button(f) { model.move(ids, to: f) } }
            Divider()
            Button("Nouveau dossier…") { folder = ""; moving = ids }
        }
    }
    /// Une session prise dans la sélection emmène toute la sélection.
    private func drop(_ items: [String], _ folder: String) -> Bool {
        let ids = Set(items.compactMap { $0.hasPrefix(Self.mark) ? UUID(uuidString: String($0.dropFirst(Self.mark.count))) : nil })
        if ids.isEmpty { return false }
        model.move(ids.isDisjoint(with: selection) ? ids : selection.union(ids), to: folder); return true
    }
    private static let mark = "passerelle-session:"

    private struct FolderRow: View {
        let folder: Folder, drop: ([String], String) -> Bool
        @State private var open = true
        @State private var target = false
        var body: some View {
            DisclosureGroup(isExpanded: $open) {
                ForEach(folder.folders) { FolderRow(folder: $0, drop: drop) }
                ForEach(folder.sessions) { s in
                    Label { HStack(spacing: 5) { Text(s.title).lineLimit(1); if let c = tabColor(s.color) { Circle().fill(c).frame(width: 7, height: 7) } } } icon: { Icon(s.art) }
                        .help([s.host, s.comment].filter { !$0.isEmpty }.joined(separator: "\n")).tag(s.id)
                        .draggable(SessionTree.mark + s.id.uuidString) { Label { Text(s.title) } icon: { Icon(s.art) }.padding(6) }
                }
            } label: {
                Label { Text(folder.name) } icon: { Icon(folder.id.isEmpty ? "dossier+⭐" : "dossier") }
                    .frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
                    .background(target ? Color.accentColor.opacity(0.3) : .clear, in: RoundedRectangle(cornerRadius: 5))
                    .dropDestination(for: String.self) { items, _ in drop(items, folder.id) } isTargeted: { target = $0 }
                    .selectionDisabled()    // sur le dossier entier, cela viserait aussi ses sessions
            }
        }
    }
}

struct MacrosPanel: View {
    @Bindable var model: AppModel
    @State private var editing: Macro?
    var body: some View {
        let recording = model.current?.macroBuffer != nil
        VStack(spacing: 0) {
            Button { model.toggleRecording() } label: {
                Label(recording ? "Terminer l'enregistrement" : "Enregistrer une macro", systemImage: recording ? "stop.circle.fill" : "record.circle").frame(maxWidth: .infinity)
            }.tint(recording ? .red : nil).disabled(model.current == nil || model.current?.isTerminal == false).padding(8)
            if recording { Text("Tout ce que vous tapez est enregistré, mots de passe compris.").font(.caption).foregroundStyle(.red).padding(.horizontal, 8) }
            List(model.macros) { m in
                Button { model.play(m) } label: { Label { Text(m.name) } icon: { Icon("▶️") } }.buttonStyle(.plain)
                    .contextMenu {
                        Button("Exécuter") { model.play(m) }
                        Button("Modifier…") { editing = m }
                        Button("Supprimer", role: .destructive) { model.saveMacros(model.macros.filter { $0.id != m.id }) }
                    }
            }
        }
        .sheet(item: $editing) { m in
            MacroEditor(macro: m) { new in model.saveMacros(model.macros.map { $0.id == new.id ? new : $0 }) }
        }
    }
}

struct MacroEditor: View {
    @State var macro: Macro
    let save: (Macro) -> Void
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        VStack(alignment: .leading) {
            TextField("Nom", text: $macro.name)
            // Le terminal attend un retour chariot, l'éditeur affiche des lignes.
            TextEditor(text: Binding(get: { macro.text.replacingOccurrences(of: "\r", with: "\n") }, set: { macro.text = $0.replacingOccurrences(of: "\n", with: "\r") }))
                .font(.body.monospaced()).accessibilityLabel("Texte envoyé")
            HStack { Spacer(); Button("Annuler", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction); Button("OK") { save(macro); dismiss() }.keyboardShortcut(.defaultAction) }
        }.padding().frame(width: 460, height: 300)
    }
}

/// Tunnels de la connexion SSH active, modifiables sans se reconnecter.
struct TunnelsView: View {
    @Bindable var model: AppModel
    @Environment(\.dismiss) private var dismiss
    @State private var new = Tunnel()
    @State private var status = ""
    private var tab: Tab? { model.current.flatMap { $0.session.kind == .ssh && $0.files != nil ? $0 : nil } }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Tunnels SSH").font(.title2)
            if let tab {
                Text("Connexion : \(tab.title)").foregroundStyle(.secondary)
                List(tab.liveTunnels) { t in
                    HStack {
                        Image(systemName: "circle.fill").foregroundStyle(.green).font(.caption2)
                        Text(t.summary)
                        Spacer()
                        Button("Arrêter") { change(tab, t, cancel: true) }
                    }
                }.frame(minHeight: 120).overlay { if tab.liveTunnels.isEmpty { Text("Aucun tunnel").foregroundStyle(.secondary) } }
                HStack { TunnelFields(tunnel: $new); Button("Démarrer") { change(tab, new, cancel: false) } }
            } else {
                Text("Ouvrez une session SSH et placez-vous sur son onglet. Les tunnels permanents se définissent dans la session, onglet Réseau.").foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, minHeight: 100)
            }
            HStack { Text(status).foregroundStyle(.red).font(.callout).lineLimit(3); Spacer(); Button("Fermer") { dismiss() }.keyboardShortcut(.cancelAction) }
        }.padding().frame(width: 600)
    }
    private func change(_ tab: Tab, _ t: Tunnel, cancel: Bool) {
        Task {
            do {
                try await tab.mux?.forward(t, cancel: cancel); status = ""
                if cancel { tab.liveTunnels.removeAll { $0.id == t.id } } else { tab.liveTunnels.append(t); new = Tunnel() }
            } catch { status = error.localizedDescription }
        }
    }
}

struct TunnelFields: View {
    @Binding var tunnel: Tunnel
    var body: some View {
        HStack {
            Picker("Type", selection: $tunnel.kind) {
                Text("Local").tag(Tunnel.Kind.local); Text("Distant").tag(Tunnel.Kind.remote); Text("Dynamique (SOCKS)").tag(Tunnel.Kind.dynamic)
            }.frame(width: 150)
            TextField("Port d'écoute", value: $tunnel.listenPort, format: .number.grouping(.never)).frame(width: 64)
            if tunnel.kind != .dynamic {
                Image(systemName: "arrow.right").accessibilityLabel("vers")
                TextField("Hôte de destination", text: $tunnel.host)
                TextField("Port de destination", value: $tunnel.port, format: .number.grouping(.never)).frame(width: 64)
            } else { Spacer() }
        }.labelsHidden().textFieldStyle(.roundedBorder)
    }
}

extension Tunnel {
    var summary: String {
        switch kind {
        case .local: "Local : port \(listenPort) de ce Mac → \(host):\(port)"
        case .remote: "Distant : port \(listenPort) du serveur → \(host):\(port)"
        case .dynamic: "SOCKS : port \(listenPort) de ce Mac"
        }
    }
}
