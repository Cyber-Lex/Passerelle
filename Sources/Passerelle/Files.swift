import AppKit
import PasserelleCore
import SwiftUI
import UniformTypeIdentifiers

@MainActor @Observable final class FilesModel {
    private(set) var fs: any RemoteFileSystem
    private(set) var path = ""
    private var all: [RemoteFile] = []
    var showHidden = false
    var files: [RemoteFile] {
        let f = (showHidden ? all : all.filter { !$0.name.hasPrefix(".") }).sorted(using: sort)
        return f.filter(\.isDirectory) + f.filter { !$0.isDirectory }
    }
    private(set) var busy = 0
    var status = ""
    var follow = true
    private(set) var closed = false          // onglet fermé : arrête la surveillance des fichiers ouverts
    private(set) var edits: [RemoteEdit] = []
    var unsent: [RemoteEdit] { edits.filter(\.isDirty) }
    @ObservationIgnored private var tasks: [UUID: Task<Void, Error>] = [:]
    var selection = Set<String>()
    var selected: [RemoteFile] { files.filter { selection.contains($0.name) } }
    var sort = [KeyPathComparator(\RemoteFile.name, comparator: .localizedStandard)]
    var isLocal: Bool { fs is LocalFiles }
    private let ssh: Mux?
    var canSudo: Bool { ssh != nil }
    var isSudo: Bool { fs is SudoFiles }
    private let temp = URL(fileURLWithPath: NSTemporaryDirectory()).appending(path: "passerelle-\(UUID())")

    private(set) var queue = TransferQueue()
    /// Un téléchargement vient d'arriver dans ce dossier du Mac.
    @ObservationIgnored var arrived: (String) -> Void = { _ in }

    init(_ fs: any RemoteFileSystem) { self.fs = fs; ssh = fs as? Mux; watchQueue() }
    private func watchQueue() {
        queue.finished = { [weak self] t in
            guard let self, t.state == .done else { return }
            if !t.isUpload { arrived(t.destination) } else if t.destination == path { Task { if let r = try? await self.fs.list(t.destination), self.path == t.destination { self.all = r.files } } }
        }
    }

    func toggleSudo() async {
        guard let ssh else { return }
        if isSudo { fs = ssh; await open(path); if !status.isEmpty { await open("") }; return }
        await attempt("Vérification…") { [self] in
            do {
                fs = try await SudoFiles(mux: ssh) { await MainActor.run { askSecret("Mode administrateur (sudo)", "Mot de passe de votre compte sur le serveur. Il n'est gardé qu'en mémoire, jusqu'à la fin de la session.") } }
                let r = try await fs.list(path); all = r.files
                // Un fichier ouvert en administrateur avant une reconnexion retrouve ses droits.
                for e in edits where e.fs is SudoFiles && !e.fs.isOpen { e.fs = fs }
            } catch is CancellationError {}
        }
    }

    private func attempt(_ label: String, _ work: @escaping @MainActor () async throws -> Void) async {
        let id = UUID(), task = Task { try await work() }
        busy += 1; status = label; tasks[id] = task
        do { try await task.value; if status == label { status = "" } } catch { status = task.isCancelled ? "Opération annulée." : error.localizedDescription }
        busy -= 1; tasks[id] = nil
    }
    func cancel() { tasks.values.forEach { $0.cancel() } }

    func open(_ target: String) async {
        await attempt("Lecture…") { [self] in
            let r = try await fs.list(target)
            path = r.path; all = r.files
        }
    }
    func up() async { await open(normalize(path + "/..")) }

    /// Modifie puis relit le dossier ; l'erreur éventuelle reste affichée.
    private func change(_ label: String, _ work: @escaping @MainActor () async throws -> Void) async {
        await attempt(label) { [self] in
            var failure: Error?
            do { try await work() } catch { failure = error }
            if let r = try? await fs.list(path) { all = r.files }
            if let failure { throw failure }
        }
    }
    private func full(_ name: String) -> String { Mux.join(path, name) }

    func upload(_ urls: [URL]) async {
        let clash = urls.map(\.lastPathComponent).filter { n in all.contains { $0.name == n } }
        if !clash.isEmpty, !confirm(isLocal ? "Remplacer sur ce Mac ?" : "Remplacer sur le serveur ?", clash.joined(separator: "\n"), action: "Remplacer") { return }
        if fs.queued { queue.add(urls.map { Transfer(upload: $0.path, to: path, on: fs) }); return }
        await change(isLocal ? "Copie…" : "Envoi…") { [self] in try await fs.upload(urls.map(\.path), to: path) }
    }
    func download(_ f: [RemoteFile]) async {
        let p = NSOpenPanel(); p.canChooseDirectories = true; p.canChooseFiles = false; p.canCreateDirectories = true; p.prompt = "Télécharger ici"
        p.directoryURL = .downloadsDirectory
        if p.runModal() == .OK, let dir = p.url { await download(f, to: dir.path) }
    }
    func download(_ f: [RemoteFile], to dir: String) async {
        let clash = f.map(\.name).filter { FileManager.default.fileExists(atPath: Mux.join(dir, $0)) }
        if !clash.isEmpty, !confirm("Remplacer sur ce Mac ?", clash.joined(separator: "\n"), action: "Remplacer") { return }
        if fs.queued { queue.add(f.map { Transfer(download: $0, from: path, to: dir, on: fs) }); return }
        await attempt("Téléchargement…") { [self] in try await fs.download(f, from: path, to: dir) }
    }
    func makeFolder(_ name: String) async { await change("Création…") { [self] in try await fs.makeFolder(full(try fresh(name))) } }
    func makeFile(_ name: String) async {
        await change("Création…") { [self] in
            let target = full(try fresh(name)), empty = temp.appending(path: UUID().uuidString)
            try FileManager.default.createDirectory(at: temp, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            try Data().write(to: empty); defer { try? FileManager.default.removeItem(at: empty) }
            try await fs.put(empty.path, target)
        }
    }
    func fullPath(_ f: RemoteFile) -> String { full(f.name) }
    func rename(_ f: RemoteFile, _ name: String) async { await change("Renommage…") { [self] in try await fs.rename(full(f.name), full(try fresh(name))) } }
    func chmod(_ f: RemoteFile, _ mode: String) async {
        await change("Permissions…") { [self] in
            guard mode.range(of: "^[0-7]{3,4}$", options: .regularExpression) != nil else { throw CommandError("Mode octal attendu, par exemple 644") }
            try await fs.chmod(full(f.name), mode)
        }
    }
    func delete(_ f: [RemoteFile]) async {
        if f.isEmpty { return }
        let folders = f.filter(\.isDirectory).count
        let detail = f.map(\.name).joined(separator: "\n") + (isLocal ? "" : (folders > 0 ? "\n\n\(folders) dossier(s) avec tout leur contenu." : "") + "\nCette action est définitive.")
        guard confirm(isLocal ? "Mettre à la corbeille ?" : isSudo ? "Supprimer du serveur en tant qu'administrateur ?" : "Supprimer du serveur ?", detail, action: "Supprimer") else { return }
        await change("Suppression…") { [self] in try await fs.delete(f, in: path) }
    }
    private func fresh(_ name: String) throws -> String {
        if all.contains(where: { $0.name == name }) { throw CommandError("« \(name) » existe déjà") }
        return try valid(name)
    }
    private func valid(_ name: String) throws -> String {
        if name.isEmpty || name == "." || name == ".." || name.contains("/") { throw CommandError("Nom invalide") }
        return name
    }

    /// Ouvre une copie locale et la renvoie au serveur à chaque enregistrement.
    func edit(_ f: RemoteFile) async {
        if isLocal { NSWorkspace.shared.open(URL(fileURLWithPath: full(f.name))); return }
        guard f.mode.hasPrefix("-") || f.isLink else { status = "Seul un fichier ordinaire peut être modifié."; return }
        let target = full(f.name)
        if edits.contains(where: { $0.remote == target }) { status = "« \(f.name) » est déjà ouvert."; return }
        if f.size > RemoteEdit.largeSize, !confirm("Ouvrir ce gros fichier ?", "« \(f.name) » fait \(f.size.formatted(.byteCount(style: .file))). Il sera téléchargé puis renvoyé en entier, et l'éditeur peut devenir lent.", action: "Ouvrir") { return }
        await attempt("Ouverture…") { [self] in
            // Un fichier ouvert avec sudo est renvoyé avec sudo.
            let e = try await RemoteEdit(fs, target, in: temp)
            // Toujours un éditeur de texte : ne jamais exécuter un script ou une application venus du serveur.
            let editor = NSWorkspace.shared.urlForApplication(toOpen: .plainText) ?? URL(fileURLWithPath: "/System/Applications/TextEdit.app")
            do { try await NSWorkspace.shared.open([e.local], withApplicationAt: editor, configuration: .init()) } catch { e.discard(); throw error }
            edits.append(e); watch()
        }
    }

    @ObservationIgnored private var watcher: Task<Void, Never>?
    private func watch() {
        if watcher != nil { return }
        // shortcut: relève les dates chaque seconde, passer à FSEvents si beaucoup de fichiers sont ouverts.
        watcher = Task { [weak self] in
            while let self, !closed, !edits.isEmpty {
                for e in edits where !e.sending && e.fs.isOpen { await send(e) }
                try? await Task.sleep(for: .seconds(1))
            }
            self?.watcher = nil
        }
    }
    func send(_ e: RemoteEdit, retry: Bool = false, force: Bool = false) async {
        guard retry || force || (e.isDirty && e.failure == nil) || (e.isDirty && e.savedSinceFailure) else { return }
        await attempt("Enregistrement de \(e.name)…") { [self] in
            guard e.fs.isOpen else { throw CommandError("La connexion est fermée. Reconnectez l'onglet puis réessayez.") }
            if try await e.sync(retry: retry, force: force) {
                status = "\(e.name) enregistré sur le serveur à \(Date.now.formatted(date: .omitted, time: .standard))"
                if let r = try? await fs.list(path) { all = r.files }
            }
        }
    }
    func close(_ e: RemoteEdit) {
        if e.isDirty, !confirm("Abandonner les modifications de « \(e.name) » ?", "Elles n'ont pas été renvoyées au serveur et la copie de ce Mac sera effacée.", action: "Abandonner") { return }
        e.discard(); edits.removeAll { $0.id == e.id }
    }
    /// Reprend les fichiers encore ouverts dans l'éditeur après une reconnexion.
    func adopt(_ old: FilesModel) {
        edits = old.edits; old.edits = []
        queue = old.queue; old.queue = TransferQueue(); watchQueue(); queue.reconnect(ssh ?? fs)
        for e in edits where !(e.fs is SudoFiles) { e.fs = fs }
        if !edits.isEmpty { watch() }
    }
    /// Fin de l'onglet. Une copie non renvoyée est gardée sur le Mac.
    func close() {
        closed = true; cancel(); queue.abandon()
        for e in edits where !e.isDirty { e.discard() }
        edits = []
        // Échoue, volontairement, s'il reste une copie non renvoyée.
        rmdir(temp.path)
    }
}

/// Fichiers ouverts dans l'éditeur, avec de quoi réparer un renvoi raté.
struct EditsList: View {
    let model: FilesModel
    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            ForEach(model.edits) { e in
                HStack(spacing: 6) {
                    Image(systemName: e.failure == nil ? "pencil.circle.fill" : "exclamationmark.triangle.fill").foregroundStyle(e.failure == nil ? .blue : .orange)
                    Text(e.name).lineLimit(1).truncationMode(.middle).help(e.remote)
                    if e.fs is SudoFiles { Text("sudo").font(.caption2).foregroundStyle(.red) }
                    Spacer(minLength: 0)
                    if e.failure != nil {
                        Button(e.isConflict ? "Écraser" : "Réessayer") {
                            if e.isConflict, !confirm("Écraser la version du serveur ?", "« \(e.name) » a changé sur le serveur depuis que vous l'avez ouvert. Ces changements seront perdus.", action: "Écraser") { return }
                            Task { await model.send(e, retry: true, force: e.isConflict) }
                        }
                        Button("Voir ma copie") { NSWorkspace.shared.activateFileViewerSelecting([e.local]) }
                    }
                    Button("Fermer", systemImage: "xmark") { model.close(e) }.labelStyle(.iconOnly).buttonStyle(.borderless).help("Ne plus renvoyer ce fichier")
                }.disabled(e.sending)
                if let f = e.failure { Text(f.localizedDescription).foregroundStyle(.orange).textSelection(.enabled) }
            }
        }.font(.caption).controlSize(.small).padding(8).background(Color.primary.opacity(0.05))
    }
}

/// File de transferts : avancement, pause, reprise.
struct TransfersList: View {
    let queue: TransferQueue
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("Transferts").fontWeight(.semibold)
                Spacer()
                if queue.active.contains(where: { $0.state != .running && $0.state != .waiting }) { Button("Tout reprendre") { queue.resumeAll() } }
                if queue.items.contains(where: \.isFinished) { Button("Effacer les terminés") { queue.clear() } }
            }
            ScrollView { LazyVStack(alignment: .leading, spacing: 7) { ForEach(queue.active + queue.items.filter(\.isFinished).reversed()) { row($0) } } }.frame(maxHeight: min(CGFloat(queue.items.count) * 50, 170))
        }.font(.caption).controlSize(.small).padding(8).background(Color.primary.opacity(0.05))
    }
    private func row(_ t: Transfer) -> some View {
        HStack(spacing: 6) {
            Image(systemName: icon(t)).foregroundStyle(color(t)).accessibilityLabel(t.isUpload ? "Envoi" : "Téléchargement")
            VStack(alignment: .leading, spacing: 2) {
                Text(t.name).lineLimit(1).truncationMode(.middle).help(t.destination)
                if !t.isFinished { ProgressView(value: min(Double(t.done), Double(max(t.total ?? 1, 1))), total: Double(max(t.total ?? 1, 1))).progressViewStyle(.linear).accessibilityLabel("Avancement de \(t.name)") }
                Text(detail(t)).foregroundStyle(color(t) == .orange ? .orange : .secondary).lineLimit(3).monospacedDigit().textSelection(.enabled)
            }
            Spacer(minLength: 0)
            if t.state == .running || t.state == .waiting { button("Mettre en pause", "pause.fill") { t.pause() } }
            else if !t.isFinished { button("Reprendre", "play.fill") { t.retry(); queue.start() } }
            if !t.isFinished { button("Annuler", "xmark") { Task { await t.cancel() } } }
        }
    }
    private func button(_ label: String, _ icon: String, _ action: @escaping () -> Void) -> some View { Button(label, systemImage: icon, action: action).labelStyle(.iconOnly).buttonStyle(.borderless).help(label) }
    private func icon(_ t: Transfer) -> String {
        switch t.state { case .done: "checkmark.circle.fill"; case .failed: "exclamationmark.triangle.fill"; case .cancelled: "xmark.circle"; default: t.isUpload ? "arrow.up.circle.fill" : "arrow.down.circle.fill" }
    }
    private func color(_ t: Transfer) -> SwiftUI.Color { switch t.state { case .done: .green; case .failed: .orange; case .cancelled, .paused, .waiting: .secondary; case .running: .blue } }
    private func size(_ n: Int64) -> String { n.formatted(.byteCount(style: .file, spellsOutZero: false)) }
    private func detail(_ t: Transfer) -> String {
        let amount = t.total.map { "\(size(t.done)) sur \(size($0))" } ?? "Préparation…"
        switch t.state {
        case .waiting: return "En attente"
        case .paused: return t.total == nil ? "En pause" : "En pause · " + amount
        case .done: return "Terminé · " + size(t.total ?? 0)
        case .cancelled: return t.note.isEmpty ? "Annulé" : "Annulé. " + t.note
        case .failed(let m): return m
        case .running:
            let left = t.secondsLeft.map { " · reste \(Duration.seconds($0).formatted(.units(allowed: [.hours, .minutes, .seconds], width: .narrow, maximumUnitCount: 2, fractionalPart: .hide)))" } ?? ""
            return amount + (t.speed > 0 ? " · \(size(Int64(t.speed)))/s" : "") + left
        }
    }
}

/// Deux panneaux : ce Mac à gauche, le serveur à droite.
struct DualFiles: View {
    let local: FilesModel, remote: FilesModel, tab: Tab
    var body: some View {
        HStack(spacing: 0) {
            FilesPanel(model: local, tab: tab, title: "Ce Mac")
            VStack(spacing: 10) {
                Button("Envoyer vers le serveur", systemImage: "arrow.right") { Task { await remote.upload(local.selected.map { URL(fileURLWithPath: local.fullPath($0)) }) } }
                    .disabled(local.selected.isEmpty || remote.busy > 0)
                Button("Copier sur ce Mac", systemImage: "arrow.left") { Task { await remote.download(remote.selected, to: local.path); if !remote.fs.queued { await local.open(local.path) } } }
                    .disabled(remote.selected.isEmpty || remote.busy > 0)
            }.labelStyle(.iconOnly).controlSize(.large).padding(6)
            FilesPanel(model: remote, tab: tab, title: "\(tab.session.kind.label) : \(tab.title)")
        }
        .onAppear { remote.arrived = { dir in if dir == local.path { Task { await local.open(dir) } } } }
    }
}

struct FilesPanel: View {
    @Bindable var model: FilesModel
    let tab: Tab
    var title: String?              // absent dans la barre latérale
    @State private var prompt: Prompt?
    @State private var text = ""
    @State private var typedPath = ""

    enum Prompt: Hashable { case folder, file, rename(RemoteFile), chmod(RemoteFile)
        var title: String {
            switch self { case .folder: "Nouveau dossier"; case .file: "Nouveau fichier"; case .rename: "Renommer"; case .chmod: "Permissions (octal)" }
        }
    }
    private func items(_ ids: Set<String>) -> [RemoteFile] { model.files.filter { ids.contains($0.name) } }

    var body: some View {
        VStack(spacing: 0) {
            if let title { Text(title).font(.system(size: 12, weight: .semibold)).lineLimit(1).frame(maxWidth: .infinity).padding(.vertical, 4).background(Color.primary.opacity(0.06)) }
            HStack(spacing: 7) {
                button("Dossier parent", "#arrow.up vert") { await model.up() }
                if !model.isLocal {
                    button("Télécharger la sélection", "#arrow.down.to.line bleu") { await model.download(model.selected) }.disabled(model.selected.isEmpty)
                    button("Envoyer dans ce dossier", "#arrow.up.to.line orange") {
                        let p = NSOpenPanel(); p.canChooseDirectories = true; p.allowsMultipleSelection = true; p.prompt = "Envoyer"
                        if p.runModal() == .OK { await model.upload(p.urls) }
                    }
                }
                button("Actualiser", "#arrow.clockwise cyan") { await model.open(model.path) }
                button("Nouveau dossier", "dossier+#plus vert") { text = ""; prompt = .folder }
                button("Nouveau fichier", "📄+#plus vert") { text = ""; prompt = .file }
                button("Supprimer la sélection", "#xmark rouge") { await model.delete(model.selected) }.disabled(model.selected.isEmpty)
                if model.canSudo {
                    button(model.isSudo ? "Quitter le mode administrateur" : "Mode administrateur (sudo)", model.isSudo ? "🔓" : "🔒") { await model.toggleSudo() }
                }
                Toggle(isOn: $model.showHidden) { Label("Afficher les fichiers cachés", systemImage: model.showHidden ? "eye" : "eye.slash").labelStyle(.iconOnly) }
                    .toggleStyle(.button).help("Afficher les fichiers cachés")
                Spacer(minLength: 0)
                if model.busy > 0 {
                    ProgressView().controlSize(.mini)
                    Button("Annuler l'opération", systemImage: "stop.circle.fill") { model.cancel() }.labelStyle(.iconOnly).foregroundStyle(.red).help("Annuler l'opération")
                }
            }
            .buttonStyle(.borderless).padding(.horizontal, 8).padding(.vertical, 5)
            TextField(model.isLocal ? "Dossier de ce Mac" : "Dossier distant", text: $typedPath).textFieldStyle(.roundedBorder).padding(.horizontal, 8).padding(.bottom, 4)
                .onSubmit { Task { await model.open(typedPath) } }
            if model.isSudo {
                Label { Text("Mode administrateur : les modifications se font avec les droits de root.") } icon: { Icon("⚠️", 14) }
                    .font(.caption).foregroundStyle(.red).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 8).padding(.bottom, 4)
            }
            Table(model.files, selection: $model.selection, sortOrder: $model.sort) {
                TableColumn("Nom", value: \.name, comparator: .localizedStandard) { f in
                    HStack(spacing: 5) {
                        Icon(Art.file(f))
                        Text(f.name).lineLimit(1).truncationMode(.middle)
                    }.help("\(f.name)\n\(f.mode)  \(f.owner)  \(f.date)")
                }.width(min: 90, ideal: title == nil ? 130 : 220)
                TableColumn("Taille", value: \.size) { f in
                    Text(f.isDirectory ? "" : f.size.formatted(.byteCount(style: .file))).foregroundStyle(.secondary).monospacedDigit().frame(maxWidth: .infinity, alignment: .trailing)
                }.width(min: 50, ideal: 66)
                TableColumn("Modifié") { f in Text(f.date).foregroundStyle(.secondary).lineLimit(1) }.width(min: 60, ideal: 110)
                TableColumn("Propriétaire", value: \.owner) { f in Text(f.owner).foregroundStyle(.secondary) }.width(min: 50, ideal: 80)
                TableColumn("Droits", value: \.mode) { f in Text(f.mode).foregroundStyle(.secondary).font(.system(size: 11, design: .monospaced)) }.width(min: 60, ideal: 84)
            }
            .font(.system(size: 12))
            .contextMenu(forSelectionType: String.self) { ids in
                let sel = items(ids)
                if let f = sel.first {
                    if sel.count == 1 {
                        if !f.isDirectory { Button(model.isLocal ? "Ouvrir" : "Modifier") { Task { await model.edit(f) } } }
                        Button("Renommer…") { text = f.name; prompt = .rename(f) }
                        if model.fs.supportsModes { Button("Permissions…") { text = ""; prompt = .chmod(f) } }
                    }
                    Button("Copier le chemin") { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(sel.map(model.fullPath).joined(separator: "\n"), forType: .string) }
                    if tab.isTerminal {
                        Button("Écrire le chemin dans le terminal") { tab.pane.process.send(data: ArraySlice(Array(sel.map { Mux.shellQuote(model.fullPath($0)) }.joined(separator: " ").utf8))) }
                    }
                    if !model.isLocal { Button("Télécharger…") { Task { await model.download(sel) } } }
                    Divider()
                    Button("Supprimer…", role: .destructive) { Task { await model.delete(sel) } }
                }
            } primaryAction: { ids in
                guard let f = items(ids).first else { return }
                // Un lien peut viser un dossier ou un fichier : on tente le dossier.
                Task {
                    let before = model.path
                    if f.isDirectory || f.isLink { await model.open(model.fullPath(f)) }
                    if !f.isDirectory, model.path == before { await model.edit(f) }
                }
            }
            .dropDestination(for: URL.self) { urls, _ in
                let local = urls.filter(\.isFileURL)
                Task { await model.upload(local) }
                return !local.isEmpty
            }
            if !model.edits.isEmpty { Divider(); EditsList(model: model) }
            if !model.queue.items.isEmpty { Divider(); TransfersList(queue: model.queue) }
            if title == nil {
                Divider()
                Toggle("Suivre le dossier du terminal", isOn: $model.follow).toggleStyle(.checkbox).font(.system(size: 11))
                    .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 8).padding(.vertical, 5)
                    .help("Fonctionne si le shell distant annonce son dossier (OSC 7)")
            }
            if !model.status.isEmpty {
                Text(model.status).font(.caption).foregroundStyle(.secondary).lineLimit(4).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(8)
            }
        }
        .onChange(of: model.path, initial: true) { typedPath = model.path; model.selection = [] }
        .alert(prompt?.title ?? "", isPresented: Binding(get: { prompt != nil }, set: { if !$0 { prompt = nil } }), presenting: prompt) { p in
            TextField("", text: $text)
            Button("Valider") {
                Task {
                    switch p {
                    case .folder: await model.makeFolder(text)
                    case .file: await model.makeFile(text)
                    case .rename(let f): await model.rename(f, text)
                    case .chmod(let f): await model.chmod(f, text)
                    }
                }
            }
            Button("Annuler", role: .cancel) {}
        }
    }

    private func button(_ label: String, _ icon: String, _ action: @escaping () async -> Void) -> some View {
        Button { Task { await action() } } label: { Icon(icon, 18).accessibilityHidden(false).accessibilityLabel(label) }.help(label)
    }
}
