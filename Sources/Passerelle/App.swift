import PasserelleCore
import SwiftUI

@main enum Main {
    @MainActor static func main() {
        if let id = ProcessInfo.processInfo.environment["PASSERELLE_ASKPASS"] { Askpass.run(id) }
        if ProcessInfo.processInfo.environment["PASSERELLE_CONSOLE"] != nil { Console.run(Array(CommandLine.arguments.dropFirst())) }
        let version = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "?"
        AppModel.shared.crashed = Diagnostics.shared.start("Passerelle \(version)"); Diagnostics.shared.watch()
        PasserelleApp.main()
    }
}

struct PasserelleApp: App {
    @NSApplicationDelegateAdaptor private var delegate: Delegate
    @State private var model = AppModel.shared
    @AppStorage("fontSize") private var fontSize = 13.0
    @AppStorage("theme") private var theme = "system"
    @AppStorage("sidebar") private var sidebar = true

    var body: some Scene {
        Window("Passerelle", id: "main") { MainView(model: model).frame(minWidth: 860, minHeight: 520).preferredColorScheme(scheme(theme)).containerBackground(.thickMaterial, for: .window) }
            .windowStyle(.hiddenTitleBar)
            .defaultSize(width: 1180, height: 768)
            .commands {
                CommandGroup(replacing: .newItem) {
                    Button("Nouveau terminal") { model.openShell() }.keyboardShortcut("t")
                    Button("Dupliquer l'onglet") { if let t = model.current { model.open(t.session) } }.keyboardShortcut("d")
                    Button("Enregistrer la sortie du terminal…") { model.current?.saveOutput() }.keyboardShortcut("s", modifiers: [.command, .shift])
                    Divider()
                    Button("Fermer l'onglet") { if let t = model.current { model.close(t) } else { NSApp.keyWindow?.close() } }.keyboardShortcut("w")
                }
                CommandGroup(after: .textEditing) {
                    Button("Rechercher dans le terminal…") { find(.showFindPanel) }.keyboardShortcut("f")
                    Button("Occurrence suivante") { find(.next) }.keyboardShortcut("g")
                    Button("Occurrence précédente") { find(.previous) }.keyboardShortcut("g", modifiers: [.command, .shift])
                }
                CommandMenu("Sessions") { SessionsMenu(model: model) }
                CommandGroup(before: .toolbar) {
                    Button("Palette de commandes…") { model.showPalette = true }.keyboardShortcut("k")
                    Divider()
                    SplitMenu(model: model)
                    Toggle("Saisie simultanée (MultiExec)", isOn: $model.broadcast)
                    Divider()
                    Button("Onglet suivant") { model.step(1) }.keyboardShortcut(.tab, modifiers: .control)
                    Button("Onglet précédent") { model.step(-1) }.keyboardShortcut(.tab, modifiers: [.control, .shift])
                    Divider()
                    Button("Agrandir le texte") { fontSize = min(fontSize + 1, 32) }.keyboardShortcut("+")
                    Button("Réduire le texte") { fontSize = max(fontSize - 1, 8) }.keyboardShortcut("-")
                    Toggle("Barre latérale", isOn: $sidebar).keyboardShortcut("b", modifiers: [.command, .option])
                    Divider()
                }
                CommandGroup(replacing: .help) {
                    Button("Journal de diagnostic") { NSWorkspace.shared.activateFileViewerSelecting([Diagnostics.shared.url]) }
                }
                CommandMenu("Outils") { ToolsMenu(model: model) }
                CommandMenu("Macros") {
                    Button(model.current?.macroBuffer == nil ? "Enregistrer une macro" : "Terminer l'enregistrement") { model.toggleRecording() }.disabled(model.current == nil)
                    Divider()
                    ForEach(model.macros) { m in Button(m.name) { model.play(m) } }
                }
            }
        WindowGroup(id: "detached", for: UUID.self) { $id in
            if let tab = model.tabs.first(where: { $0.id == id }) {
                PaneView(model: model, tab: tab).navigationTitle(tab.title).frame(minWidth: 400, minHeight: 260)
                    .preferredColorScheme(scheme(theme)).onAppear { model.giveKeyboard(to: tab) }.onDisappear { model.reattach(tab.id) }
            } else { CloseWindow() }
        }.defaultSize(width: 900, height: 600)
        // L'onglet détaché n'existe plus au lancement suivant : macOS rouvrirait une fenêtre vide.
        .restorationBehavior(.disabled)
        Window("Outils réseau", id: "network") { NetworkView(model: model).preferredColorScheme(scheme(theme)) }
            .defaultSize(width: 640, height: 460).restorationBehavior(.disabled).commandsRemoved()
        Settings { SettingsView().preferredColorScheme(scheme(theme)) }
    }

    private func scheme(_ s: String) -> ColorScheme? { s == "light" ? .light : s == "dark" ? .dark : nil }
    private func find(_ action: NSFindPanelAction) {
        let item = NSMenuItem(); item.tag = Int(action.rawValue)
        model.current?.pane.performFindPanelAction(item)
    }
}

/// Fenêtre d'un onglet qui n'existe plus, rouverte par macOS ou restée après sa fermeture.
private struct CloseWindow: View {
    @Environment(\.dismiss) private var dismiss
    var body: some View { Color.clear.onAppear { dismiss() } }
}

final class Delegate: NSObject, NSApplicationDelegate {
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        let tabs = AppModel.shared.tabs, n = tabs.filter { $0.running && $0.session.kind != .shell && $0.x11 == nil }.count
        let unsent = tabs.flatMap(\.unsent)
        let moving = tabs.compactMap(\.files).reduce(0) { $0 + $1.queue.active.count }
        let detail = (moving == 0 ? "" : "\n\(moving) transfert(s) en cours ou en pause seront abandonnés.") + (unsent.isEmpty ? "" : "\nModifications pas encore sur le serveur : \(unsent.map(\.name).joined(separator: ", ")). Vos copies seront montrées dans le Finder.")
        guard n == 0 && unsent.isEmpty || confirm("Quitter Passerelle ?", "\(n) connexion(s) active(s) seront coupées.\(detail)", action: "Quitter") else { return .terminateCancel }
        if !unsent.isEmpty { NSWorkspace.shared.activateFileViewerSelecting(unsent.map(\.local)) }
        AppModel.shared.rememberOpen()
        // Laisse aux bureaux distants le temps de prévenir le serveur, sans jamais bloquer la sortie.
        let desktops = tabs.compactMap(\.desktop)
        tabs.forEach { $0.stop() }
        if desktops.allSatisfy(\.isEnded) { return .terminateNow }
        Task {
            for _ in 0..<40 where !desktops.allSatisfy(\.isEnded) { try? await Task.sleep(for: .milliseconds(50)) }
            sender.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { Diagnostics.shared.log("dernière fenêtre fermée"); return true }
    func applicationWillTerminate(_ notification: Notification) { AppModel.shared.stopX11(); Diagnostics.shared.end("fermeture normale") }
}

// MARK: menus partagés entre la barre de menus et le ruban

struct SessionsMenu: View {
    let model: AppModel
    var body: some View {
        Button("Nouvelle session…") { model.editing = Session() }.keyboardShortcut("n")
        Divider()
        ForEach(model.sessions.sorted { $0.title.localizedStandardCompare($1.title) == .orderedAscending }) { s in
            Button(s.folder.isEmpty ? s.title : "\(s.folder)/\(s.title)", art: s.art) { model.open(s) }
        }
        Divider()
        Button("Exporter les sessions…") { model.exportSessions(model.sessions) }.disabled(model.sessions.isEmpty)
        Button("Importer des sessions Passerelle…") { model.importSessions() }
        Button("Revenir à une copie automatique…") { model.restoreCopy() }
        Divider()
        Button("Importer ~/.ssh/config") { model.importSSHConfig() }
        Button("Importer des sessions MobaXterm…") { model.importMobaXterm() }
    }
}

struct SplitMenu: View {
    let model: AppModel
    var body: some View {
        ForEach(Array(PaneLayout.allCases.enumerated()), id: \.element) { i, l in
            Button(l.rawValue, systemImage: l.icon) { model.setLayout(l) }.keyboardShortcut(KeyEquivalent(Character("\(i + 1)")), modifiers: [.command, .option])
        }
    }
}

struct Tool: Identifiable {
    let name: String, icon: String, command: String
    var id: String { name }
    static let all = [
        Tool(name: "Générateur de clés SSH", icon: "🔑", command: "ssh-keygen -t ed25519"),
        Tool(name: "Clés de l'agent SSH", icon: "🗝️", command: "ssh-add -l"),
        Tool(name: "Ports réseau ouverts", icon: "🚪", command: "lsof -nP -iTCP -sTCP:LISTEN"),
        Tool(name: "Processus", icon: "📈", command: "top -o cpu"),
        Tool(name: "Interfaces réseau", icon: "🌐", command: "ifconfig"),
        Tool(name: "Matériel et système", icon: "💻", command: "system_profiler SPSoftwareDataType SPHardwareDataType"),
        Tool(name: "Table ASCII", icon: "🔤", command: "man ascii"),
    ]
}

struct ToolsMenu: View {
    let model: AppModel
    @Environment(\.openWindow) private var openWindow
    var body: some View {
        Button("Tunnels SSH…", art: "🚇") { model.showTunnels = true }
        Button("Outils réseau…", art: "📶") { openNetwork(model, openWindow) }
        Button("Affichage graphique distant (X11)…", art: "#macwindow.on.rectangle noir") { model.showX11 = true }
        Divider()
        ForEach(Tool.all) { t in Button(t.name, art: t.icon) { model.openShell(t.command, name: t.name) } }
    }
}

struct ServerButtons: View {
    let model: AppModel
    var body: some View {
        Button("Serveur web (HTTP)…", art: "🌍") { model.serve(.http) }
        Button("Serveur TFTP…", art: "📡") { model.serve(.tftp) }
    }
}

let tabColors: [(String, Color)] = [("Rouge", .red), ("Orange", .orange), ("Jaune", .yellow), ("Vert", .green), ("Bleu", .blue), ("Violet", .purple)]
func tabColor(_ name: String) -> Color? { tabColors.first { $0.0 == name }?.1 }

// MARK: fenêtre principale

struct MainView: View {
    @Bindable var model: AppModel
    @AppStorage("sidebar") private var sidebar = true
    @AppStorage("sidebarWidth") private var savedWidth = 240.0
    @State private var dragged: Double?      // largeur pendant le geste : les réglages ne sont écrits qu'à la fin
    @Environment(\.accessibilityReduceMotion) private var still
    @State private var section = SideTab.sessions
    @State private var dragStart: Double?

    var body: some View {
        VStack(spacing: 0) {
            Ribbon(model: model)
            HStack(spacing: 0) {
                SideRail(section: $section, open: $sidebar)
                if sidebar {
                    VStack(spacing: 0) {
                        QuickConnect(model: model)
                        Sidebar(model: model, section: section)
                    }
                    .frame(width: dragged ?? savedWidth).card()
                    .transition(.move(edge: .leading).combined(with: .opacity))
                    Color.clear.frame(width: 8).contentShape(Rectangle()).pointerStyle(.columnResize)
                        .gesture(DragGesture(coordinateSpace: .global).onChanged { g in
                            if dragStart == nil { dragStart = savedWidth }
                            dragged = min(max((dragStart ?? savedWidth) + g.translation.width, 190), 520)
                        }.onEnded { _ in savedWidth = dragged ?? savedWidth; dragged = nil; dragStart = nil })
                }
                VStack(spacing: 0) {
                    TabStrip(model: model)
                    VStack(spacing: 0) {
                        if model.focused == nil || model.panes.isEmpty { HomeView(model: model).transition(.opacity) } else { Panes(model: model) }
                        if let t = model.current, t.session.kind == .ssh { MonitoringBar(tab: t) }
                    }.card()
                }
            }.padding([.trailing, .bottom], 8)
            .animation(still ? nil : .smooth(duration: 0.22), value: sidebar)
        }
        .ignoresSafeArea(.container, edges: .top)
        .navigationTitle(model.current?.title ?? "Passerelle")
        .sheet(item: $model.editing) { SessionEditor(session: $0, isNew: !model.sessions.contains($0)) }
        .sheet(isPresented: $model.showTunnels) { TunnelsView(model: model) }
        .sheet(isPresented: $model.showPalette, onDismiss: { if let id = model.focused { model.focus(id) } }) { PaletteView(model: model) }
        .sheet(isPresented: $model.showX11) { X11Guide(model: model) }
        .sheet(isPresented: Binding(get: { !model.editingMany.isEmpty }, set: { if !$0 { model.editingMany = [] } })) { GroupEditor(model: model, sessions: model.editingMany) }
        .sheet(item: $model.mobaImport) { MobaIconsView(model: model, found: $0) }
        .alert("Passerelle", isPresented: Binding(get: { model.error != nil }, set: { if !$0 { model.error = nil } })) {} message: { Text(model.error ?? "") }
        // Comme dans l'original, le panneau de fichiers s'ouvre dès la connexion SSH.
        .onChange(of: model.current?.sideFiles.map(ObjectIdentifier.init)) { _, new in
            if new == nil { if section == .files { section = .sessions } } else if model.current?.session.browser == true { section = .files }
        }
        // Un tunnel ouvert après coup remplace la vue de l'onglet : le clavier doit la suivre.
        .onChange(of: model.current.map { ObjectIdentifier($0.responder) }) { if let id = model.focused { model.focus(id) } }
    }
}

extension View {
    /// Panneau arrondi posé sur le fond de la fenêtre.
    func card() -> some View {
        let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
        return background(Color(nsColor: .controlBackgroundColor)).clipShape(shape).overlay { shape.strokeBorder(Color.primary.opacity(0.1)).allowsHitTesting(false) }
    }
}

/// Zone vide de la barre : la glisser déplace la fenêtre, un double clic suit le réglage de macOS.
private struct WindowHandle: NSViewRepresentable {
    final class Handle: NSView {
        override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
        // Une barre d'outils vide : macOS agrandit la zone de titre et y centre les boutons de la fenêtre.
        override func viewDidMoveToWindow() {
            guard let window, window.toolbar == nil else { return }
            window.toolbar = NSToolbar(); window.toolbarStyle = .unified; window.titlebarSeparatorStyle = .none
        }
        override func mouseDown(with event: NSEvent) {
            guard event.clickCount == 2 else { window?.performDrag(with: event); return }
            switch UserDefaults.standard.string(forKey: "AppleActionOnDoubleClick") { case "Minimize": window?.performMiniaturize(nil); case "None": break; default: window?.performZoom(nil) }
        }
    }
    func makeNSView(context: Context) -> Handle { Handle() }
    func updateNSView(_ v: Handle, context: Context) {}
}

struct Ribbon: View {
    @Bindable var model: AppModel
    @State private var fullScreen = false
    @AppStorage("sidebar") private var sidebar = true
    @AppStorage("theme") private var theme = "system"
    @Environment(\.colorScheme) private var scheme
    @Environment(\.openSettings) private var openSettings
    @AppStorage("fontSize") private var fontSize = 13.0

    var body: some View {
        HStack(spacing: 0) {
            RibbonButton("Session", "écran bleu+#plus vert", help: "Démarrer une nouvelle session distante (⌘N)") { model.editing = Session() }
            RibbonMenu("Serveurs", "🗄️") { ServerButtons(model: model) }
            RibbonMenu("Outils", "🧰") { ToolsMenu(model: model) }
            RibbonMenu("Sessions", "⭐") { SessionsMenu(model: model) }
            separator
            RibbonMenu("Affichage", "🔎") {
                Toggle("Barre latérale", isOn: $sidebar)
                Button("Agrandir le texte") { fontSize = min(fontSize + 1, 32) }
                Button("Réduire le texte") { fontSize = max(fontSize - 1, 8) }
                Button("Basculer thème clair / sombre") { theme = scheme == .dark ? "light" : "dark" }
                Button("Plein écran") { NSApp.keyWindow?.toggleFullScreen(nil) }
            }
            RibbonMenu("Diviser", "#square.split.2x2.fill violet") { SplitMenu(model: model) }
            RibbonButton("MultiExec", "🔱", on: model.broadcast, help: "Envoyer la saisie à tous les terminaux visibles") { model.broadcast.toggle() }
            RibbonButton("Rechercher", "#magnifyingglass bleu", help: "Palette de commandes (⌘K)") { model.showPalette = true }
            RibbonButton("Tunnels", "🚇", help: "Tunnels SSH") { model.showTunnels = true }
            separator
            RibbonButton("Réglages", "⚙️", help: "Réglages (⌘,)") { openSettings() }
            Spacer()
            RibbonButton("Serveur X", "#xmark noir", help: "Ouvrir l'écran X11") {
                if !X11.useXQuartz { model.showX11Screen() } else if X11.state == .ready { X11.launch() } else { model.showX11 = true }
            }
            RibbonButton("Quitter", "#power rouge", help: "Quitter Passerelle") { NSApp.terminate(nil) }
        }
        // Les boutons de la fenêtre partagent cette barre, sauf en plein écran où macOS les masque.
        .padding(.leading, fullScreen ? 8 : 84).padding(.trailing, 8).frame(height: 68)
        .background { WindowHandle() }
        .onReceive(NotificationCenter.default.publisher(for: NSWindow.willEnterFullScreenNotification)) { if let w = main($0) { fullScreen = true; w.toolbar?.isVisible = false } }
        .onReceive(NotificationCenter.default.publisher(for: NSWindow.willExitFullScreenNotification)) { if main($0) != nil { fullScreen = false } }
        .onReceive(NotificationCenter.default.publisher(for: NSWindow.didExitFullScreenNotification)) { main($0)?.toolbar?.isVisible = true }
    }
    /// La fenêtre principale, si c'est elle qui change de mode. En plein écran, sa barre d'outils vide deviendrait opaque et cacherait le ruban.
    private func main(_ n: Notification) -> NSWindow? { (n.object as? NSWindow).flatMap { $0.identifier?.rawValue.hasPrefix("main") == true ? $0 : nil } }
    private var separator: some View { Divider().frame(height: 34).padding(.horizontal, 6) }
}

private struct RibbonLabel: View {
    let title: String, icon: String
    var body: some View {
        VStack(spacing: 2) {
            Icon(icon, 32)
            Text(title).font(.system(size: 11, weight: .medium)).foregroundStyle(.primary.opacity(0.85)).lineLimit(1).fixedSize()
        }.frame(minWidth: 56, minHeight: 56).padding(.horizontal, 3).contentShape(Rectangle())
    }
}
struct RibbonStyle: ButtonStyle {
    var on = false
    var filled = false      // carte visible même sans survol
    @State private var hover = false
    @Environment(\.accessibilityReduceMotion) private var still
    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: 10, style: .continuous), pressed = configuration.isPressed
        configuration.label
            .background(on ? Color.orange.opacity(0.28) : Color.primary.opacity(pressed ? 0.16 : hover ? 0.09 : filled ? 0.045 : 0), in: shape)
            .overlay { if filled || on { shape.strokeBorder(on ? Color.orange.opacity(0.6) : Color.primary.opacity(hover ? 0.18 : 0.07)) } }
            .scaleEffect(pressed && !still ? 0.96 : 1)
            .animation(still ? nil : .snappy(duration: 0.16), value: hover).animation(still ? nil : .snappy(duration: 0.12), value: pressed)
            .onHover { hover = $0 }
    }
}
struct RibbonButton: View {
    let title: String, icon: String, on: Bool, help: String, action: () -> Void
    init(_ title: String, _ icon: String, on: Bool = false, help: String, action: @escaping () -> Void) {
        self.title = title; self.icon = icon; self.on = on; self.help = help; self.action = action
    }
    var body: some View {
        Button(action: action) { RibbonLabel(title: title, icon: icon) }.buttonStyle(RibbonStyle(on: on)).help(help)
            .accessibilityAddTraits(on ? .isSelected : [])
    }
}
struct RibbonMenu<Content: View>: View {
    let title: String, icon: String, content: Content
    init(_ title: String, _ icon: String, @ViewBuilder content: () -> Content) {
        self.title = title; self.icon = icon; self.content = content()
    }
    var body: some View {
        Menu { content } label: { RibbonLabel(title: title, icon: icon) }
            .menuStyle(.button).buttonStyle(RibbonStyle()).menuIndicator(.hidden).fixedSize()
    }
}

/// Champ de saisie arrondi avec un symbole.
struct Field: View {
    let icon: String, prompt: String
    @Binding var text: String
    var size = 13.0
    @FocusState private var focused: Bool
    var body: some View {
        HStack(spacing: 7) {
            Image(systemName: icon).foregroundStyle(.secondary).font(.system(size: size - 2)).accessibilityHidden(true)
            TextField(prompt, text: $text).textFieldStyle(.plain).font(.system(size: size)).focused($focused)
        }
        .padding(.horizontal, 10).padding(.vertical, size * 0.48).background(Color.primary.opacity(0.06), in: Capsule())
        .overlay { Capsule().strokeBorder(focused ? Color.accentColor : Color.primary.opacity(0.08), lineWidth: focused ? 2 : 1) }
        .contentShape(Capsule()).onTapGesture { focused = true }
    }
}

struct QuickConnect: View {
    let model: AppModel
    @State private var text = ""
    var body: some View {
        Field(icon: "bolt.fill", prompt: "Connexion rapide…", text: $text).padding(8)
            .help("utilisateur@hôte:port").accessibilityLabel("Connexion rapide SSH")
            .onSubmit { if !text.isEmpty { model.quickConnect(text); text = "" } }
    }
}

// MARK: onglets

struct TabStrip: View {
    @Bindable var model: AppModel
    @Environment(\.openWindow) private var openWindow
    @Environment(\.accessibilityReduceMotion) private var still
    @Namespace private var space
    @State private var renaming: Tab?
    @State private var name = ""
    @State private var frames: [Tab.ID: CGRect] = [:]
    @State private var dragging: Tab.ID?

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 4) {
                Button { model.focused = nil } label: { Icon("🏠").frame(width: 34, height: 28).contentShape(Rectangle()) }
                    .buttonStyle(.plain).background { if model.focused == nil { selected(nil) } }
                    .help("Accueil").accessibilityLabel("Accueil")
                ForEach(Array(model.tabs.filter { !model.detached.contains($0.id) }.enumerated()), id: \.element.id) { i, t in tab(i + 1, t) }
                Button { model.openShell() } label: { Image(systemName: "plus").frame(width: 28, height: 28).contentShape(Rectangle()) }
                    .buttonStyle(RibbonStyle()).help("Nouveau terminal (⌘T)").accessibilityLabel("Nouveau terminal")
            }.padding(.horizontal, 2).coordinateSpace(.named("onglets"))
            .animation(still ? nil : .snappy(duration: 0.2), value: model.focused).animation(still ? nil : .snappy(duration: 0.2), value: model.tabs.map(\.id))
        }
        .frame(height: 36)
        .alert("Renommer l'onglet", isPresented: Binding(get: { renaming != nil }, set: { if !$0 { renaming = nil } }), presenting: renaming) { t in
            TextField("Nom", text: $name); Button("Valider") { if !name.isEmpty { t.title = name } }; Button("Annuler", role: .cancel) {}
        }
    }
    private let tabShape = RoundedRectangle(cornerRadius: 9, style: .continuous)
    /// Fond de l'onglet actif : il glisse d'un onglet à l'autre.
    private func selected(_ tint: Color?) -> some View {
        tabShape.fill(Color(nsColor: .controlBackgroundColor)).overlay { tabShape.fill(tint?.opacity(0.4) ?? .clear) }.overlay { tabShape.strokeBorder((tint ?? .accentColor).opacity(0.7)) }
            .shadow(color: .black.opacity(0.12), radius: 3, y: 1).matchedGeometryEffect(id: "actif", in: space)
    }

    private func tab(_ number: Int, _ t: Tab) -> some View {
        let active = model.focused == t.id, tint = tabColor(t.color)
        return HStack(spacing: 6) {
            Button { model.show(t.id) } label: {
                HStack(spacing: 6) {
                    Icon(t.art).saturation(t.running ? 1 : 0).opacity(t.running ? 1 : 0.55)
                    Text("\(number). \(t.title)").font(.system(size: 12, weight: active ? .semibold : .regular)).lineLimit(1).frame(maxWidth: 190)
                }.contentShape(Rectangle())
            }.accessibilityLabel("\(t.title), \(t.running ? "actif" : "terminé")")
            Button("Fermer \(t.title)", systemImage: "xmark") { model.close(t) }.labelStyle(.iconOnly).font(.system(size: 9, weight: .bold)).foregroundStyle(.secondary)
        }
        .buttonStyle(.plain).padding(.horizontal, 10).frame(height: 28)
        .background { if active { selected(tint) } else { tabShape.fill(tint?.opacity(0.25) ?? Color.primary.opacity(0.05)) } }
        .opacity(dragging == t.id ? 0.7 : 1)
        .onGeometryChange(for: CGRect.self) { $0.frame(in: .named("onglets")) } action: { frames[t.id] = $0 }
        .highPriorityGesture(DragGesture(minimumDistance: 6, coordinateSpace: .named("onglets")).onChanged { g in
            dragging = t.id
            // Milieu dépassé : sans cela, un onglet large et un étroit s'échangeraient sans fin.
            guard let mine = frames[t.id], let over = model.tabs.first(where: { o in o.id != t.id && !model.detached.contains(o.id) && frames[o.id].map { $0.minX <= g.location.x && g.location.x <= $0.maxX } == true }), let r = frames[over.id] else { return }
            if r.midX > mine.midX ? g.location.x > r.midX : g.location.x < r.midX { model.move(t.id, onto: over.id) }
        }.onEnded { _ in dragging = nil })
        .contextMenu {
            Button("Déplacer à gauche") { model.move(t, by: -1) }
            Button("Déplacer à droite") { model.move(t, by: 1) }
            Divider()
            Button("Renommer l'onglet…") { name = t.title; renaming = t }
            Menu("Couleur de l'onglet") {
                Button("Aucune") { t.color = "" }
                ForEach(tabColors, id: \.0) { c in Button(c.0) { t.color = c.0 } }
            }
            Button("Dupliquer l'onglet") { model.open(t.session) }
            Button("Détacher l'onglet") { model.detach(t); openWindow(id: "detached", value: t.id) }
            if let r = t.desktop { Button("Envoyer Ctrl + Alt + Suppr") { r.sendCtrlAltDel() } } else { Button("Enregistrer la sortie…") { t.saveOutput() } }
            Divider()
            Button("Fermer l'onglet") { model.close(t) }
            Button("Fermer les autres onglets") { model.closeOthers(t) }
        }
    }
}

// MARK: accueil

struct HomeView: View {
    let model: AppModel
    @State private var search = ""
    var body: some View {
        ScrollView {
            VStack(spacing: 22) {
                HStack(spacing: 14) {
                    Image(nsImage: NSApp.applicationIconImage).resizable().frame(width: 96, height: 96).accessibilityHidden(true)
                    Text("Passerelle").font(.system(size: 40, weight: .bold, design: .rounded))
                }.padding(.top, 40)
                if model.crashed {
                    HStack(spacing: 10) {
                        Text("La dernière fois, Passerelle ne s'est pas fermée normalement.")
                        Button("Voir le journal") { NSWorkspace.shared.activateFileViewerSelecting([Diagnostics.shared.url]); model.crashed = false }
                        Button("Ignorer") { model.crashed = false }
                    }.font(.callout).padding(10).background(Color.orange.opacity(0.15), in: RoundedRectangle(cornerRadius: 10))
                }
                HStack(spacing: 12) {
                    Button { model.openShell() } label: { Label { Text("Démarrer un terminal local") } icon: { Icon("#chevron.right noir", 18) }.padding(.horizontal, 8) }
                    if model.tabs.isEmpty, !recover.isEmpty {
                        Button { recover.forEach(model.open) } label: { Label { Text("Rouvrir les sessions précédentes") } icon: { Icon("♻️", 18) }.padding(.horizontal, 8) }
                    }
                }.controlSize(.large)
                Field(icon: "magnifyingglass", prompt: "Rechercher une session ou saisir un serveur…", text: $search, size: 15).frame(width: 520)
                    .onSubmit { if let s = shown.first, !search.isEmpty { model.open(s) } else if !search.isEmpty { model.quickConnect(search) } }
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 76, maximum: 76), spacing: 8)], spacing: 8) {
                    ForEach([SessionKind.ssh, .rdp, .vnc, .sftp, .ftp, .telnet, .mosh, .serial, .s3], id: \.self) { k in
                        Button { var s = Session(); s.kind = k; model.editing = s } label: {
                            VStack(spacing: 7) { Icon(k.art, 40); Text(k.label).font(.system(size: 12, weight: .medium)) }.frame(width: 76, height: 80).contentShape(Rectangle())
                        }.buttonStyle(RibbonStyle(filled: true)).help("Nouvelle session \(k.label)")
                    }
                }.frame(maxWidth: 788).padding(.horizontal, 20)
                VStack(alignment: .leading, spacing: 8) {
                    if !shown.isEmpty { Text(search.isEmpty ? "Sessions récentes" : "Résultats").font(.headline) }
                    LazyVGrid(columns: Array(repeating: GridItem(.fixed(196), spacing: 8), count: 3), spacing: 8) {
                        ForEach(shown) { s in
                            Button { model.open(s) } label: {
                                HStack { Icon(s.art, 20); Text(s.title).lineLimit(1); Spacer() }
                                    .padding(.horizontal, 10).padding(.vertical, 9).contentShape(Rectangle())
                            }.buttonStyle(RibbonStyle(filled: true)).help(s.host)
                        }
                    }
                }.frame(width: 604, alignment: .leading)
            }.frame(maxWidth: .infinity).padding(.bottom, 30)
        }.background { LinearGradient(colors: [Color.accentColor.opacity(0.13), .clear], startPoint: .top, endPoint: .center) }
    }
    private var recover: [Session] { model.previous.compactMap { id in model.sessions.first { $0.id == id } } }
    private var shown: [Session] {
        search.isEmpty ? model.recent.compactMap { id in model.sessions.first { $0.id == id } } : Array(model.sessions.filter { $0.matches(search) }.prefix(9))
    }
}

extension Session {
    func matches(_ s: String) -> Bool { [title, host, folder, user, comment].contains { $0.localizedCaseInsensitiveContains(s) } }
}

// MARK: réglages

struct SettingsView: View {
    @AppStorage("theme") private var theme = "system"
    @AppStorage("fontSize") private var fontSize = 13.0
    @AppStorage("fontName") private var fontName = ""
    @AppStorage("cursor") private var cursor = "block"
    @AppStorage("scrollback") private var scrollback = 10_000
    @AppStorage("optionMeta") private var optionMeta = false
    @AppStorage("monitoring") private var monitoring = true
    @AppStorage("scheme") private var schemeName = "Automatique"
    @AppStorage("highlight") private var highlight = true
    private let fonts = NSFontManager.shared.availableFontNames(with: .fixedPitchFontMask) ?? []

    var body: some View {
        Form {
            Picker("Thème", selection: $theme) { Text("Comme macOS").tag("system"); Text("Clair").tag("light"); Text("Sombre").tag("dark") }
            Section("Terminal") {
                Picker("Couleurs", selection: $schemeName) { ForEach(TerminalScheme.all) { Text($0.name).tag($0.name) } }
                Toggle("Colorer les mots importants (erreurs, avertissements, adresses…)", isOn: $highlight)
                Picker("Police", selection: $fontName) { Text("SF Mono").tag(""); ForEach(fonts, id: \.self) { Text($0).tag($0) } }
                Stepper("Taille : \(Int(fontSize))", value: $fontSize, in: 8...32)
                Picker("Curseur", selection: $cursor) { Text("Bloc").tag("block"); Text("Souligné").tag("underline"); Text("Barre").tag("bar") }
                TextField("Lignes d'historique (nouveaux onglets)", value: $scrollback, format: .number.grouping(.never))
                Toggle("Option sert de touche Méta", isOn: $optionMeta).help("Laisser désactivé sur un clavier français pour taper | { } [ ] \\")
            }
            Section("SSH") { Toggle("Surveillance distante", isOn: $monitoring) }
        }.formStyle(.grouped).frame(width: 460)
    }
}
