import AppKit
import PasserelleCore
import SwiftTerm
import SwiftUI
import UniformTypeIdentifiers
import WebKit

@MainActor @Observable final class Tab: Identifiable, @preconcurrency LocalProcessTerminalViewDelegate {
    let id = UUID()
    let session: Session
    var art: String
    private(set) var pane = TerminalPane(frame: NSRect(x: 0, y: 0, width: 800, height: 480))
    var title: String
    var running = false
    var mux: Mux?
    var directory: String?      // dossier annoncé par le shell distant (OSC 7)
    var files: FilesModel?
    var localFiles: FilesModel?     // panneau de gauche des sessions SFTP, FTP et S3
    var web: WKWebView?
    var stats: HostStats?
    var desktop: DesktopController?
    var color: String
    var macroBuffer: [UInt8]?       // enregistrement de macro en cours
    var liveTunnels: [Tunnel]
    @ObservationIgnored private var gatewayPane: TerminalPane?
    /// Panneau d'avant une reconnexion, dont les fichiers ouverts passent au nouveau.
    @ObservationIgnored private var oldFiles: FilesModel?
    /// Le serveur a refusé le mot de passe enregistré : le redemander au lieu de le renvoyer.
    @ObservationIgnored private var refused = false
    /// Modifications enregistrées dans l'éditeur mais pas sur le serveur.
    var unsent: [RemoteEdit] { (files?.unsent ?? []) + (oldFiles?.unsent ?? []) }
    @ObservationIgnored private var statsDate = Date.now

    /// La vue qui reçoit le clavier.
    var responder: NSView { desktop?.view ?? web ?? pane }
    /// Fichiers du panneau latéral ; un onglet de fichiers les montre déjà en grand.
    var sideFiles: FilesModel? { localFiles == nil ? files : nil }
    /// Vrai si la saisie va à un terminal : seuls ces onglets reçoivent MultiExec et les macros.
    var isTerminal: Bool { desktop == nil && web == nil && localFiles == nil }

    /// Onglet de l'écran X11 intégré.
    let x11: X11Server?

    init(_ session: Session, x11: X11Server? = nil) {
        self.x11 = x11
        art = session.art
        self.session = session
        title = session.title; color = session.color; liveTunnels = session.tunnels
        preparePane()
    }
    private func preparePane() {
        pane.processDelegate = self
        pane.changeScrollback(max(500, UserDefaults.standard.object(forKey: "scrollback") as? Int ?? 10_000))
        pane.restrictClipboard()
        pane.onSaveOutput = { [weak self] in self?.saveOutput() }
    }

    private var environment: [String: String] {
        var env = ProcessInfo.processInfo.environment
        env["TERM"] = "xterm-256color"; env["COLORTERM"] = "truecolor"; env["TERM_PROGRAM"] = "Passerelle"
        if env["LANG"] == nil { env["LANG"] = "en_US.UTF-8" }
        return env
    }

    func start() {
        Diagnostics.shared.log("onglet \(id.uuidString.prefix(4)) : ouverture \(session.kind.rawValue)")
        if let files { oldFiles = files }
        stats = nil; files = nil; localFiles = nil; mux = nil; desktop = nil; web = nil; liveTunnels = session.tunnels
        if let g = gatewayPane { g.processDelegate = nil; if g.process.running { g.end() }; gatewayPane = nil }
        var env = environment
        do {
            if session.log { try openLog() }
            // Chemin court : un socket Unix est limité à 104 octets.
            let path = NSTemporaryDirectory() + "psl-" + UUID().uuidString.prefix(8)
            switch session.kind {
            case .shell:
                let shell = env["SHELL"] ?? "/bin/zsh", name = "-" + (shell as NSString).lastPathComponent
                run(shell, session.command.isEmpty ? [] : ["-c", session.command + "; exec \"$SHELL\" -l"], env, name: name)
            case .serial:
                try session.validate()
                runConsole(try session.consoleArguments(), env)
            case .telnet where !session.usesSSHGateway: runConsole(try session.consoleArguments(), env)
            case .mosh:
                guard let mosh = ["/opt/homebrew/bin/mosh", "/usr/local/bin/mosh", "/opt/local/bin/mosh"].first(where: FileManager.default.isExecutableFile) else {
                    throw CommandError("Mosh n'est pas installé sur ce Mac. Avec Homebrew : brew install mosh")
                }
                // mosh cherche mosh-client dans le PATH, réduit pour une application lancée depuis le Finder.
                env["PATH"] = (mosh as NSString).deletingLastPathComponent + ":" + (env["PATH"] ?? "/usr/bin:/bin")
                run(mosh, try session.moshArguments(locale: env["LC_ALL"] ?? env["LC_CTYPE"] ?? env["LANG"] ?? "en_US.UTF-8"), env)
            case .web:
                let v = WKWebView(); v.allowsBackForwardNavigationGestures = true
                v.load(URLRequest(url: try session.webURL())); web = v; running = true
            case .ftp, .s3:
                let label = session.kind == .s3 ? "Clé secrète" : "Mot de passe"
                let anonymous = session.kind == .ftp && session.user.isEmpty
                guard let secret = anonymous ? "" : savedPassword() ?? askSecret("Connexion \(session.kind.label)", "\(label) de \(session.user) sur \(session.title)") else { throw CommandError("Connexion annulée.") }
                openFiles(session.kind == .s3 ? try S3Files(session, secret: secret) : try FTPFiles(session, password: secret))
            case .ssh, .sftp:
                if session.savedPassword { env.merge(Askpass.environment(for: session)) { $1 } }
                mux = Mux(controlPath: path)
                guard session.x11 else { run("/usr/bin/ssh", try session.sshArguments(controlPath: path), env); break }
                if X11.useXQuartz {
                    env["DISPLAY"] = X11.display
                    if env["DISPLAY"] == nil { pane.feed(text: "[X11 : \(X11.state.advice) Voir Outils > Affichage graphique distant (X11).]\r\n") }
                    run("/usr/bin/ssh", try session.sshArguments(controlPath: path), env); break
                }
                running = true; let variables = env
                Task {
                    var env = variables, xauth: String?
                    do { let s = try await AppModel.shared.x11Server(); env["DISPLAY"] = s.display; xauth = s.xauth }
                    catch { env["DISPLAY"] = nil; pane.feed(text: "[X11 : \(error.localizedDescription)]\r\n") }
                    guard running, mux?.controlPath == path else { return }      // onglet fermé entre-temps
                    do { run("/usr/bin/ssh", try session.sshArguments(controlPath: path, xauth: xauth), env) } catch { running = false; pane.feed(text: "\r\n\(error.localizedDescription)\r\n") }
                }
            case .vnc where x11 != nil: try openDesktop(nil)
            case .rdp, .vnc, .telnet:
                guard session.usesSSHGateway else { try openDesktop(nil); return }
                let port = try freePort(for: session)
                pane.feed(text: "Ouverture du tunnel SSH vers \(session.host) par \(session.jumpHosts)…\r\n")
                run("/usr/bin/ssh", try session.gatewayArguments(controlPath: path, localPort: port), env)
                let m = Mux(controlPath: path); mux = m
                Task {
                    while running, mux?.controlPath == path {
                        if await m.isReady() {
                            do { if session.kind == .telnet { try openTelnet(port) } else { try openDesktop(port) } } catch { pane.feed(text: "\r\n\(error.localizedDescription)\r\n") }
                            return
                        }
                        try? await Task.sleep(for: .milliseconds(400))
                    }
                }
            }
        } catch { pane.feed(text: "\r\n\(error.localizedDescription)\r\n") }
    }

    private func run(_ exe: String, _ args: [String], _ env: [String: String], name: String? = nil) {
        running = true
        pane.startProcess(executable: exe, args: args, environment: env.map { "\($0)=\($1)" }, execName: name,
                          currentDirectory: NSHomeDirectory())
    }

    private func savedPassword() -> String? { session.savedPassword ? Passwords.get(session.id.uuidString) : nil }
    private func runConsole(_ spec: [String], _ env: [String: String]) {
        run(Bundle.main.executablePath ?? "", spec, env.merging(["PASSERELLE_CONSOLE": "1"]) { $1 })
    }
    /// Le tunnel occupe déjà le terminal de l'onglet : Telnet s'ouvre dans un second, qui le remplace à l'écran.
    private func openTelnet(_ port: Int) throws {
        let spec = try session.consoleArguments(through: port)
        gatewayPane = pane; pane = TerminalPane(frame: pane.frame); preparePane(); pane.onUserInput = gatewayPane?.onUserInput
        pane.logFile = gatewayPane?.logFile; gatewayPane?.logFile = nil
        runConsole(spec, environment)
    }
    private func openFiles(_ fs: any RemoteFileSystem) {
        let l = FilesModel(LocalFiles()), f = FilesModel(fs)
        localFiles = l; adopt(f); running = true
        Task { await l.open(""); await f.open("") }
    }

    private func adopt(_ f: FilesModel) {
        if let oldFiles { f.adopt(oldFiles); oldFiles.close() }
        oldFiles = nil; files = f
    }

    private func openDesktop(_ port: Int?) throws {
        let c = session.kind == .vnc ? VNCController(session, socket: x11?.socket) : RDPController(session)
        c.onEnd = { [weak self, weak c] in
            guard let self, let c, desktop === c else { return }
            if mux != nil { pane.end(); mux = nil }
            running = false; refused = c.refused
            Diagnostics.shared.log("onglet \(id.uuidString.prefix(4)) : bureau terminé")
        }
        desktop = c; running = true
        // Laisse SwiftUI placer la vue : la taille de l'onglet fixe la résolution demandée.
        Task {
            try? await Task.sleep(for: .milliseconds(250))
            guard desktop === c else { return }
            do { try c.start(password: refused ? nil : savedPassword(), through: port) }
            catch { desktop = nil; running = false; pane.feed(text: "\r\n\(error.localizedDescription)\r\n") }
        }
    }

    func stop() {
        running = false     // un écran X11 encore en démarrage ne doit plus lancer ssh
        desktop?.stop(); web?.stopLoading(); files?.close(); oldFiles?.close(); oldFiles = nil
        if let g = gatewayPane, g.process.running { g.end() }
        if pane.process.running { pane.end() }
        try? pane.logFile?.close(); pane.logFile = nil
    }

    func saveOutput() {
        let p = NSSavePanel(); p.nameFieldStringValue = title.replacingOccurrences(of: "/", with: "-") + ".txt"
        guard p.runModal() == .OK, let url = p.url else { return }
        do { try pane.getTerminal().getBufferAsData().write(to: url, options: .atomic) } catch { AppModel.shared.error = error.localizedDescription }
    }

    private func openLog() throws {
        let dir = URL.libraryDirectory.appending(path: "Logs/Passerelle")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let name = session.title.replacingOccurrences(of: "/", with: "-").replacingOccurrences(of: ":", with: "-")
        let stamp = Date.now.formatted(.verbatim("\(year: .defaultDigits)-\(month: .twoDigits)-\(day: .twoDigits) \(hour: .twoDigits(clock: .twentyFourHour, hourCycle: .zeroBased)).\(minute: .twoDigits).\(second: .twoDigits)", timeZone: .current, calendar: .current))
        let url = dir.appending(path: "\(name) \(stamp) \(id.uuidString.prefix(4)).log")
        try Data().write(to: url, options: .withoutOverwriting)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
        pane.logFile = try FileHandle(forWritingTo: url)
    }

    /// Tourne tant que l'onglet est affiché : attend la connexion, puis relève l'état du serveur.
    func monitor() async {
        while !Task.isCancelled {
            if running, let mux {
                if !session.kind.usesSSH { return }
                if files == nil {
                    if await mux.isReady(), self.mux?.controlPath == mux.controlPath {
                        if session.kind == .sftp { openFiles(mux); return }
                        let f = FilesModel(mux); f.follow = session.followFolder; adopt(f)
                        if session.browser { await f.open(directory ?? "") }
                    }
                } else if UserDefaults.standard.object(forKey: "monitoring") as? Bool ?? true {
                    let now = Date.now
                    stats = try? await mux.stats(previous: stats, seconds: now.timeIntervalSince(statsDate))
                    statsDate = now
                } else { stats = nil }
            }
            try? await Task.sleep(for: .seconds(files == nil ? 1 : 3))
        }
    }

    func sizeChanged(source: LocalProcessTerminalView, newCols: Int, newRows: Int) {}
    func setTerminalTitle(source: LocalProcessTerminalView, title: String) {
        if session.name.isEmpty, !title.isEmpty { self.title = title }
    }
    func hostCurrentDirectoryUpdate(source: TerminalView, directory: String?) {
        guard let directory, let path = URL(string: directory)?.path, path.hasPrefix("/"), path != self.directory else { return }
        self.directory = path
        if let files, files.follow { Task { await files.open(path) } }
    }
    func processTerminated(source: TerminalView, exitCode: Int32?) {
        Diagnostics.shared.log("onglet \(id.uuidString.prefix(4)) : programme terminé, code \(exitCode.map(String.init) ?? "inconnu")")
        if source === gatewayPane { if pane.process.running { pane.end() }; return }
        if desktop == nil || mux != nil { running = false }
        if mux != nil { desktop?.stop() }
        stats = nil
        try? pane.logFile?.close(); pane.logFile = nil
    }
}

/// Port libre sur l'interface locale, le même à chaque fois pour une session : FreeRDP mémorise le certificat par hôte et port.
private func freePort(for s: Session) throws -> Int {
    let preferred = 49152 + (Int(s.id.uuid.0) << 8 | Int(s.id.uuid.1)) % 16000
    for port in [preferred, 0] {
        let fd = socket(AF_INET, SOCK_STREAM, 0); defer { close(fd) }
        var a = sockaddr_in(); a.sin_family = sa_family_t(AF_INET); a.sin_addr.s_addr = UInt32(0x7F00_0001).bigEndian; a.sin_port = in_port_t(port).bigEndian
        var n = socklen_t(MemoryLayout<sockaddr_in>.size), yes: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &yes, 4)
        let ok = withUnsafeMutablePointer(to: &a) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(fd, $0, n) == 0 && getsockname(fd, $0, &n) == 0 } }
        if ok { return Int(UInt16(bigEndian: a.sin_port)) }
    }
    throw CommandError("Aucun port local libre")
}

enum PaneLayout: String, CaseIterable, Identifiable {
    case single = "Un volet", columns = "Deux colonnes", rows = "Deux lignes", grid = "Quatre volets"
    var id: String { rawValue }
    var count: Int { self == .single ? 1 : self == .grid ? 4 : 2 }
    var icon: String {
        switch self {
        case .single: "rectangle"
        case .columns: "rectangle.split.2x1"
        case .rows: "rectangle.split.1x2"
        case .grid: "rectangle.split.2x2"
        }
    }
}

@MainActor @Observable final class AppModel {
    static let shared = AppModel()
    static let copies = URL.applicationSupportDirectory.appending(path: "Passerelle/copies")
    private let store = JSONStore<Session>(url: .applicationSupportDirectory.appending(path: "Passerelle/sessions.json"), backups: copies)
    private let macroStore = JSONStore<Macro>(url: .applicationSupportDirectory.appending(path: "Passerelle/macros.json"))
    private(set) var sessions: [Session] = []
    private(set) var macros: [Macro] = []
    private(set) var detached = Set<Tab.ID>()
    private(set) var recent: [Session.ID] = (UserDefaults.standard.stringArray(forKey: "recent") ?? []).compactMap(UUID.init)
    var showTunnels = false
    private(set) var tabs: [Tab] = []
    private(set) var panes: [Tab.ID] = []   // onglets visibles, dans l'ordre des volets
    var focused: Tab.ID?
    private(set) var layout = PaneLayout.single
    var broadcast = false {
        // Comme l'original, MultiExec montre plusieurs terminaux à la fois.
        didSet { if broadcast, !oldValue, layout == .single { let n = tabs.filter(\.isTerminal).count; if n > 1 { setLayout(n > 2 ? .grid : .columns) } } }
    }
    var editing: Session?
    var editingMany: [Session] = []
    var showPalette = false
    var showX11 = false
    var networkHost = ""                    // proposé à l'ouverture des outils réseau
    var mobaImport: MobaImport?
    /// La dernière exécution ne s'est pas terminée normalement.
    var crashed = false
    var error: String?
    private var readOnly = false
    private var macrosReadOnly = false

    var current: Tab? { tabs.first { $0.id == focused } }

    init() {
        do { sessions = try store.load() } catch {
            readOnly = true   // ne jamais écraser un fichier qu'on n'a pas su relire
            self.error = "Sessions illisibles, enregistrement désactivé : \(store.url.path)\n\(error.localizedDescription)"
        }
        do { macros = try macroStore.load() } catch { macrosReadOnly = true; self.error = "Macros illisibles : \(error.localizedDescription)" }
    }

    // MARK: macros

    func saveMacros(_ new: [Macro]) {
        if macrosReadOnly { error = "Enregistrement désactivé : le fichier de macros est illisible."; return }
        do { try macroStore.save(new); macros = new } catch { self.error = error.localizedDescription }
    }
    func toggleRecording() {
        guard let t = current, t.isTerminal else { return }
        guard let bytes = t.macroBuffer else { t.macroBuffer = []; return }
        t.macroBuffer = nil
        let text = String(decoding: bytes, as: UTF8.self)
        if !text.isEmpty { saveMacros(macros + [Macro(name: "Macro \(macros.count + 1)", text: text)]) }
    }
    func play(_ m: Macro) { if let t = current, t.isTerminal { input(ArraySlice(Array(m.text.utf8)), from: t) } }

    // MARK: sessions

    @discardableResult private func commit(_ new: [Session]) -> Bool {
        if readOnly { error = "Enregistrement désactivé : le fichier de sessions est illisible."; return false }
        do { try store.save(new); sessions = new; return true } catch { self.error = error.localizedDescription; return false }
    }
    @discardableResult func save(_ s: Session) -> Bool {
        guard commit(sessions.contains { $0.id == s.id } ? sessions.map { $0.id == s.id ? s : $0 } : sessions + [s]) else { return false }
        for t in tabs where t.session.id == s.id { t.art = s.art }   // l'onglet déjà ouvert suit
        return true
    }
    func delete(_ list: [Session]) {
        guard !list.isEmpty, confirm(list.count == 1 ? "Supprimer la session « \(list[0].title) » ?" : "Supprimer \(list.count) sessions ?",
                                     (list.count == 1 ? "" : list.prefix(12).map(\.title).joined(separator: "\n") + (list.count > 12 ? "\n…" : "") + "\n\n") + "Leurs mots de passe enregistrés seront effacés du Trousseau. Une copie des sessions, sans mots de passe, reste dans les copies automatiques.", action: "Supprimer") else { return }
        let ids = Set(list.map(\.id))
        if commit(sessions.filter { !ids.contains($0.id) }) { list.forEach { Passwords.delete($0.id.uuidString) } }
    }
    /// Applique le même changement à plusieurs sessions, en une seule écriture : toutes ou aucune.
    @discardableResult func update(_ ids: Set<Session.ID>, _ change: (inout Session) -> Void) -> Bool {
        var new = sessions
        for i in new.indices where ids.contains(new[i].id) {
            change(&new[i])
            do { try new[i].validate() } catch { self.error = "« \(new[i].title) » : \(error.localizedDescription)\nAucune session n'a été modifiée."; return false }
        }
        guard new != sessions else { return true }
        guard commit(new) else { return false }
        for t in tabs { if let s = new.first(where: { $0.id == t.session.id }) { t.art = s.art } }
        return true
    }
    static func tidy(_ folder: String) -> String { folder.split(separator: "/").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }.joined(separator: "/") }
    func move(_ ids: Set<Session.ID>, to folder: String) { update(ids) { $0.folder = Self.tidy(folder) } }

    func exportSessions(_ list: [Session]) {
        let p = NSSavePanel(); p.nameFieldStringValue = "Sessions Passerelle.json"; p.prompt = "Exporter"
        p.message = "\(list.count) session(s), sans aucun mot de passe. Le fichier contient les adresses, les noms d'utilisateur et vos commentaires."
        guard p.runModal() == .OK, let url = p.url else { return }
        do {
            try SessionArchive(list).data().write(to: url, options: .atomic)
            try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
        } catch { self.error = error.localizedDescription }
    }
    func importSessions() {
        let p = NSOpenPanel(); p.message = "Fichier exporté par Passerelle"; p.allowedContentTypes = [.json]
        guard p.runModal() == .OK, let url = p.url else { return }
        do { add(try SessionArchive.read(try Data(contentsOf: url), known: sessions)) } catch { self.error = error.localizedDescription }
    }
    /// Revient à une copie automatique. L'état actuel est lui-même copié avant.
    func restoreCopy() {
        guard FileManager.default.fileExists(atPath: Self.copies.path) else { error = "Aucune copie automatique pour l'instant : la première est faite à la prochaine modification d'une session."; return }
        let p = NSOpenPanel(); p.message = "Copies faites avant chaque modification"; p.directoryURL = Self.copies; p.allowedContentTypes = [.json]
        guard p.runModal() == .OK, let url = p.url else { return }
        do {
            let old = try JSONDecoder().decode([Session].self, from: Data(contentsOf: url))
            guard confirm("Remplacer vos \(sessions.count) sessions par cette copie ?", "\(url.deletingPathExtension().lastPathComponent) : \(old.count) session(s). L'état actuel sera copié avant.", action: "Remplacer") else { return }
            let locked = readOnly; readOnly = false
            if !commit(old) { readOnly = locked }
        } catch { self.error = "Copie illisible : \(error.localizedDescription)" }
    }

    func importSSHConfig() {
        do {
            add(Importers.sshConfig(try String(contentsOf: .homeDirectory.appending(path: ".ssh/config"), encoding: .utf8)))
        } catch { self.error = "~/.ssh/config : \(error.localizedDescription)" }
    }
    func importMobaXterm() {
        let p = NSOpenPanel(); p.message = "Fichier .mxtsessions ou MobaXterm.ini"
        guard p.runModal() == .OK, let url = p.url else { return }
        do {
            let data = try Data(contentsOf: url)
            var icons: [UUID: Int] = [:]
            let found = fresh(Importers.mobaXterm(String(data: data, encoding: .utf8) ?? String(data: data, encoding: .windowsCP1252) ?? "", icons: &icons))
            icons = icons.filter { i in found.contains { $0.id == i.key } }
            if icons.isEmpty { add(found) } else { mobaImport = MobaImport(sessions: found, icons: icons) }
        } catch { self.error = error.localizedDescription }
    }
    private func fresh(_ found: [Session]) -> [Session] { found.filter { f in !sessions.contains { $0.name == f.name && $0.folder == f.folder && $0.host == f.host } } }
    func add(_ found: [Session]) {
        let new = fresh(found)
        if new.isEmpty { error = "Aucune nouvelle session trouvée." } else { commit(sessions + new) }
    }

    // MARK: onglets

    func open(_ s: Session) {
        do {
            try s.validate()
            let t = Tab(s)
            t.pane.onUserInput = { [weak self, weak t] in if let t { self?.input($0, from: t) } }
            tabs.append(t); show(t.id); t.start()
            if sessions.contains(where: { $0.id == s.id }) {
                recent = Array(([s.id] + recent.filter { $0 != s.id }).prefix(9))
                UserDefaults.standard.set(recent.map(\.uuidString), forKey: "recent")
            }
        } catch { self.error = error.localizedDescription }
    }

    // MARK: écran X11 intégré

    @ObservationIgnored private var x11: X11Server?
    @ObservationIgnored private var x11Starting: Task<X11Server, Error>?
    private var x11Tab: Tab? { tabs.first { $0.x11 != nil } }
    /// L'écran commun à toutes les sessions, démarré au premier besoin.
    func x11Server() async throws -> X11Server {
        if let x11, x11.isRunning { return x11 }
        if let x11Starting { return try await x11Starting.value }
        let start = Task { try await X11Server(tools: X11.tools, width: 1200, height: 800) }
        x11Starting = start; defer { x11Starting = nil }
        x11?.stop(); if let old = x11Tab { close(old, quietly: true) }
        let s = try await start.value
        Diagnostics.shared.log("écran X11 intégré démarré")
        s.windowsChanged = { [weak self] n in self?.x11Windows(n) }
        x11 = s; return s
    }
    /// L'onglet apparaît avec la première fenêtre et disparaît avec la dernière.
    private func x11Windows(_ n: Int) {
        if n == 0 { if let t = x11Tab, !detached.contains(t.id), x11Automatic { close(t, quietly: true) } }
        else if x11Tab == nil, x11Shown == 0 { x11Automatic = true; openX11Tab() }
        x11Shown = n
    }
    @ObservationIgnored private var x11Shown = 0
    @ObservationIgnored private var x11Automatic = false
    private func openX11Tab() {
        guard let x11 else { return }
        if let t = x11Tab { show(t.id); return }
        var s = Session(); s.kind = .vnc; s.name = "Écran X11"; s.host = "localhost"; s.icon = "#macwindow.on.rectangle noir"
        let t = Tab(s, x11: x11); tabs.append(t); show(t.id); t.start()
    }
    func showX11Screen() {
        Task { do { _ = try await x11Server(); if x11Tab == nil { x11Automatic = false }; openX11Tab() } catch { self.error = error.localizedDescription } }
    }
    func stopX11() { x11?.stop(); x11 = nil }

    func openShell(_ command: String = "", name: String = "") { var s = Session(); s.kind = .shell; s.command = command; s.name = name; open(s) }

    /// Partage un dossier dans un onglet, par la même relance que Telnet.
    func serve(_ kind: FileServer.Kind) {
        let p = NSOpenPanel(), write = NSButton(checkboxWithTitle: "Accepter aussi les nouveaux fichiers envoyés par les appareils", target: nil, action: nil)
        p.canChooseDirectories = true; p.canChooseFiles = false; p.prompt = "Partager"
        p.message = "Tout le réseau local pourra lire ce dossier, sans mot de passe, tant que l'onglet reste ouvert. Les fichiers cachés ne sont pas partagés."
        if kind == .tftp { p.accessoryView = write; p.isAccessoryViewDisclosed = true }
        guard p.runModal() == .OK, let folder = p.url?.path else { return }
        let spec = [Bundle.main.executablePath ?? "", kind.rawValue, folder, kind == .http ? "8080" : "69", kind == .tftp && write.state == .on ? "rw" : "ro"]
        openShell("PASSERELLE_CONSOLE=1 " + spec.map(Mux.shellQuote).joined(separator: " "), name: "Serveur \(kind.rawValue.uppercased())")
    }

    /// « utilisateur@hôte:port »
    func quickConnect(_ text: String) {
        var s = Session(), rest = text.trimmingCharacters(in: .whitespaces)
        if let at = rest.lastIndex(of: "@") { s.user = String(rest[..<at]); rest = String(rest[rest.index(after: at)...]) }
        if rest.filter({ $0 == ":" }).count == 1, let c = rest.firstIndex(of: ":") {
            guard let p = Int(rest[rest.index(after: c)...]) else { error = "Port invalide"; return }
            s.port = p; rest = String(rest[..<c])
        }
        s.host = rest; open(s)
    }

    private func input(_ data: ArraySlice<UInt8>, from tab: Tab) {
        if tab.macroBuffer != nil { tab.macroBuffer!.append(contentsOf: data) }
        let targets = broadcast && panes.contains(tab.id) ? tabs.filter { panes.contains($0.id) } : [tab]
        for t in targets where t.running && t.isTerminal { t.pane.process.send(data: data) }
    }

    /// Collage sans frappe, pour envoyer un même texte à tous les volets.
    func pasteEverywhere() {
        guard let t = current, t.isTerminal, let text = NSPasteboard.general.string(forType: .string), !text.isEmpty else { return }
        let n = tabs.filter { panes.contains($0.id) && $0.running && $0.isTerminal }.count
        if confirm("Coller dans \(n) terminaux ?", String(text.prefix(400)), action: "Coller") { input(ArraySlice(Array(text.replacingOccurrences(of: "\n", with: "\r").utf8)), from: t) }
    }

    func show(_ id: Tab.ID) {
        if !panes.contains(id) {
            if panes.count < layout.count { panes.append(id) }
            else { panes[panes.firstIndex { $0 == focused } ?? 0] = id }
        }
        focus(id)
    }

    func focus(_ id: Tab.ID) {
        focused = id
        if let t = current { giveKeyboard(to: t) { self.focused == id } }
    }
    func giveKeyboard(to tab: Tab, while wanted: @escaping () -> Bool = { true }) {
        // SwiftUI insère la vue dans la fenêtre plus tard, parfois après une animation.
        Task {
            for _ in 0..<40 {
                try? await Task.sleep(for: .milliseconds(25))
                guard wanted() else { return }
                let v = tab.responder
                if let w = v.window { w.makeFirstResponder(v); return }
            }
        }
    }

    func setLayout(_ l: PaneLayout) {
        layout = l
        var ids = ([focused].compactMap { $0 } + panes).reduce(into: [Tab.ID]()) { if !$0.contains($1) { $0.append($1) } }
        ids += tabs.map(\.id).filter { !ids.contains($0) && !detached.contains($0) }
        if broadcast { ids = ids.filter { id in tabs.contains { $0.id == id && $0.isTerminal } } }
        let kept = ids.prefix(l.count)
        panes = tabs.map(\.id).filter(kept.contains)
        if l == .single { broadcast = false }
        if let id = panes.first(where: { $0 == focused }) ?? panes.first { focus(id) }
    }

    func close(_ tab: Tab, quietly: Bool = false) {
        let unsent = tab.unsent
        if quietly || tab.x11 != nil {} else if !unsent.isEmpty {
            if !confirm("Fermer sans renvoyer les modifications ?", "Pas encore sur le serveur : \(unsent.map(\.name).joined(separator: ", ")).\nVos copies restent sur ce Mac, dans un dossier temporaire que macOS finit par vider.", action: "Fermer") { return }
            NSWorkspace.shared.activateFileViewerSelecting(unsent.map(\.local))
        } else if tab.running, tab.session.kind != .shell,
           !confirm("Fermer « \(tab.title) » ?", "La connexion et ses tunnels seront coupés." + (tab.files?.queue.active.isEmpty == false ? " Les transferts en cours seront abandonnés." : ""), action: "Fermer") { return }
        tab.stop()
        remove(tab)
        tabs.removeAll { $0.id == tab.id }; detached.remove(tab.id)
    }
    /// Retire l'onglet des volets et choisit le suivant.
    private func remove(_ tab: Tab) {
        panes.removeAll { $0 == tab.id }
        if let next = tabs.last(where: { $0.id != tab.id && !panes.contains($0.id) && !detached.contains($0.id) }), panes.count < layout.count { panes.append(next.id) }
        if focused == tab.id { focused = nil; if let id = panes.last { focus(id) } }
    }
    func detach(_ tab: Tab) { detached.insert(tab.id); remove(tab) }
    func reattach(_ id: Tab.ID) { if detached.remove(id) != nil, tabs.contains(where: { $0.id == id }) { show(id) } }
    /// Fait glisser un onglet à la place d'un autre.
    func move(_ id: Tab.ID, onto target: Tab.ID) {
        guard id != target, let from = tabs.firstIndex(where: { $0.id == id }), let to = tabs.firstIndex(where: { $0.id == target }) else { return }
        tabs.insert(tabs.remove(at: from), at: to)
    }
    func move(_ tab: Tab, by delta: Int) {
        let list = tabs.filter { !detached.contains($0.id) }
        if let i = list.firstIndex(where: { $0.id == tab.id }), list.indices.contains(i + delta) { move(tab.id, onto: list[i + delta].id) }
    }
    func closeOthers(_ tab: Tab) { for t in tabs where t.id != tab.id && !detached.contains(t.id) { close(t) } }

    /// Sessions enregistrées encore ouvertes, pour les retrouver au prochain lancement.
    func rememberOpen() { UserDefaults.standard.set(tabs.map(\.session.id).filter { id in sessions.contains { $0.id == id } }.map(\.uuidString), forKey: "previous") }
    let previous = (UserDefaults.standard.stringArray(forKey: "previous") ?? []).compactMap(UUID.init)

    func step(_ delta: Int) {
        let list = tabs.filter { !detached.contains($0.id) }
        guard let i = list.firstIndex(where: { $0.id == focused }) else { return }
        show(list[(i + delta + list.count) % list.count].id)
    }
}
